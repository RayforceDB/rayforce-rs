//! Verify the `rayforce-q` Q IPC client against a mock Q server (raw TCP that
//! speaks the Q wire protocol). No `q` binary required.
#![allow(
    clippy::unwrap_used,
    reason = "test helpers outside #[test], which clippy.toml's test allowances do not reach"
)]

mod serve;
mod subscribe;

use crate::common::col;
use crate::support;

use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;
use std::time::{Duration, Instant};

use rayforce::q::{Keepalive, MsgType};
use rayforce::types::{Elem, List, Str, Sym, Table, Timespan, Type, Vector, F64, I64};
use rayforce::{q, ErrorCode, Runtime, Value};
use support::linger;
use support::wire::{
    answer_first, char_vec, dict, drain_one, frame, list, long_vec, q_peer, read_frame, sym_vec,
    table, RESPONSE, SYNC,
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
    Runtime::scope(|rt| {
        let response = msg(&table(
            &["seq", "sym"],
            &[long_vec(&[1, 2, 3]), sym_vec(&["AAPL", "MSFT", "GOOG"])],
        ));
        let port = spawn_mock(response);

        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap();
        let v = conn.execute("select from fixmsgs where i > 0").unwrap();

        let t: Value<Table> = v.try_into().unwrap();
        assert_eq!(t.shape(), (3, 2));
        assert_eq!(
            col::<I64>(&t, "seq")
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        let sym = col::<Sym>(&t, "sym");
        assert_eq!(sym.get(0)?.flatten().unwrap(), "AAPL");
        assert_eq!(sym.get(2)?.flatten().unwrap(), "GOOG");
        Ok(())
    })
    .unwrap();
}

#[test]
fn q_surfaces_server_error() {
    Runtime::scope(|rt| {
        // Q error frame: type -128 then a NUL-terminated message.
        let mut body = vec![(-128i8).to_le_bytes()[0]];
        body.extend_from_slice(b"type\0");
        let port = spawn_mock(msg(&body));

        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap();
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
    Runtime::scope(|rt| {
        let mut garbled = long_vec(&[1]);
        garbled.push(0);
        let (garbled, good) = (msg(&garbled), msg(&long_vec(&[7])));
        let port = q_peer(move |mut sock| {
            let _ = answer_first(&mut sock, &garbled) && answer_first(&mut sock, &good);
        });
        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap();

        let err = conn.execute("1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");

        let v: Value<Vector<I64>> = conn.execute("7").unwrap().try_into().unwrap();
        assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(7)]);
        Ok(())
    })
    .unwrap();
}

/// The q server reads the request and hangs up without answering, as one that
/// crashed or was restarted mid-exchange does.
#[test]
fn execute_fails_with_io_when_the_q_server_goes_away() {
    Runtime::scope(|rt| {
        let port = q_peer(|mut sock| {
            drain_one(&mut sock);
        });
        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .unwrap();
        assert!(conn.is_alive());

        let err = conn.execute("1+1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(!conn.is_alive(), "the failed exchange shut it");

        // The connection is shut, so the next call fails with `Io` too.
        let err = conn.execute("1+1").unwrap_err();
        assert_eq!(err.code(), ErrorCode::Io, "{err}");
        assert!(
            format!("{conn:?}").ends_with("open: false, .. }"),
            "{conn:?}"
        );
        Ok(())
    })
    .unwrap();
}

/// The reply comes after the timeout ran out. The failed exchange shut the
/// connection, so the next call fails rather than taking that late reply as
/// its own.
#[test]
fn execute_fails_with_io_when_its_timeout_runs_out() {
    Runtime::scope(|rt| {
        let (late, next) = (msg(&long_vec(&[1])), msg(&long_vec(&[2])));
        let port = q_peer(move |mut sock| {
            if drain_one(&mut sock) {
                thread::sleep(Duration::from_millis(400));
                let _ = sock.write_all(&late).is_ok() && answer_first(&mut sock, &next);
            }
        });
        let opts = q::ConnectOptions::default().request_timeout(Duration::from_millis(200));
        let conn = q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts).unwrap();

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

/// The address is `HOST:PORT`; rayforce-q resolves a host name itself, and
/// an IPv6 address is written in brackets.
#[test]
fn an_address_is_a_host_name_or_an_ip_with_its_port() {
    Runtime::scope(|rt| {
        let opts = q::ConnectOptions::default();
        let v4 = q_peer(linger);
        q::Connection::connect(rt, &format!("localhost:{v4}"), &opts)?;
        let v6 = support::peer_at("[::1]:0", support::wire::q_login, linger);
        let conn = q::Connection::connect(rt, &format!("[::1]:{v6}"), &opts)?;
        assert!(
            format!("{conn:?}").contains(&format!("\"[::1]:{v6}\"")),
            "{conn:?}"
        );
        let e = q::Connection::connect(rt, "localhost", &opts).expect_err("no port");
        assert_eq!(e.code(), ErrorCode::Domain, "{e}");
        Ok(())
    })
    .unwrap();
}

/// The connect timeout bounds the connect and the login alone: a request
/// may take longer. The peer answers 400 ms after the request.
#[test]
fn a_connect_timeout_does_not_bound_a_request() {
    Runtime::scope(|rt| {
        let answer = msg(&long_vec(&[1]));
        let port = q_peer(move |mut sock| {
            if drain_one(&mut sock) {
                thread::sleep(Duration::from_millis(400));
                let _ = sock.write_all(&answer);
                linger(sock);
            }
        });
        let opts = q::ConnectOptions::default().connect_timeout(Duration::from_millis(200));
        let conn = q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts)?;
        conn.execute("1")?;
        Ok(())
    })
    .unwrap();
}

/// A value q's wire cannot carry, such as a lambda, is refused with `domain`
/// before anything is sent, by `q::encode` and `Connection::send` alike, as
/// `Subscription::send` refuses it; the connection stays open.
#[test]
fn a_value_the_q_wire_cannot_carry_is_domain() {
    Runtime::scope(|rt| {
        let lambda = rt.eval("(fn [x] x)")?;
        let encoded = q::encode(&lambda, MsgType::Sync).unwrap_err();
        assert_eq!(encoded.code(), ErrorCode::Domain, "{encoded}");

        let port = spawn_mock(msg(&long_vec(&[7])));
        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?;
        let sent = conn.send(&lambda).unwrap_err();
        assert_eq!(sent.code(), ErrorCode::Domain, "{sent}");
        assert!(format!("{conn:?}").contains("open: true"), "{conn:?}");
        Ok(())
    })
    .unwrap();
}

/// `send` encodes a value as a sync frame and decodes the answer, as
/// `execute` does for text.
#[test]
fn send_round_trips_a_value() {
    Runtime::scope(|rt| {
        let (tx, rx) = std::sync::mpsc::channel();
        let answer = msg(&long_vec(&[7]));
        let port = q_peer(move |mut sock| {
            if let Some(request) = read_frame(&mut sock) {
                let _ = tx.send(request);
                let _ = sock.write_all(&answer);
            }
        });
        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?;

        let v: Value<Vector<I64>> = conn
            .send(Value::<Vector<I64>>::try_from([1i64, 2, 3])?)?
            .try_into()?;
        assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(7)]);
        assert_eq!(rx.recv().unwrap(), (SYNC, long_vec(&[1, 2, 3])));
        Ok(())
    })
    .unwrap();
}

#[test]
fn close_hangs_up_on_the_peer() {
    Runtime::scope(|rt| {
        let (tx, rx) = std::sync::mpsc::channel();
        let port = q_peer(move |sock| {
            support::linger(sock);
            let _ = tx.send(());
        });
        let conn = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )?;
        conn.close();
        assert!(
            rx.recv_timeout(Duration::from_secs(5)).is_ok(),
            "the peer never saw the close"
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_rejects_big_endian_messages() {
    Runtime::scope(|rt| {
        let err = q::decode_response(rt, &msg_big_endian(&long_vec(&[1, 2, 3]))).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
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
        let v = rayforce::Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
        let frame = q::encode(&v, MsgType::Response).unwrap();

        // Header: little-endian, the message type asked for, not compressed,
        // and a size covering the whole message.
        assert_eq!(frame[0], 1, "little-endian flag");
        assert_eq!(frame[1], 2, "response");
        assert_eq!(frame[2], 0, "uncompressed");
        assert_eq!(
            u32::from_le_bytes([frame[4], frame[5], frame[6], frame[7]]) as usize,
            frame.len()
        );

        let back: Value<Vector<I64>> = q::decode_response(rt, &frame).unwrap().try_into().unwrap();
        assert_eq!(
            back.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        Ok(())
    })
    .unwrap();
}

#[test]
fn encode_stamps_the_message_type_asked_for() {
    Runtime::scope(|_rt| {
        let v = Value::try_from(42)?;
        for (kind, byte) in [
            (MsgType::Async, 0),
            (MsgType::Sync, 1),
            (MsgType::Response, 2),
        ] {
            assert_eq!(q::encode(&v, kind)?[1], byte, "{kind:?}");
        }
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
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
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
        let t: Value<Table> = v.try_into().unwrap();
        assert_eq!(t.shape(), (3, 4));
        assert_eq!(t.column_names()?, ["px", "note", "seq", "sym"]);
        assert_eq!(
            col::<F64>(&t, "px")
                .iter()
                .map(F64::get)
                .collect::<Vec<_>>(),
            [Some(1.5), Some(2.5), Some(3.5)]
        );
        assert_eq!(
            col::<I64>(&t, "seq")
                .iter()
                .map(I64::get)
                .collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );
        let sym = col::<Sym>(&t, "sym");
        assert_eq!(sym.get(1)?.flatten().unwrap(), "MSFT");
        // A string vector, as `decode_response` gives it, not a list.
        let note = col::<Str>(&t, "note");
        assert_eq!(note.get(0)?.flatten().unwrap(), "a");
        assert_eq!(note.get(1)?.flatten().unwrap(), "bc");
        assert_eq!(note.get(2)?, Some(None), "the empty string is the null");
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
        let want: Value<Table> = q::decode_response(rt, &projection)
            .unwrap()
            .try_into()
            .unwrap();

        let names = vec!["sym".to_string(), "note".to_string(), "px".to_string()];
        let got = q::decode_response_cols(rt, &msg(&wide_table()), &names).unwrap();
        let got: Value<Table> = got.try_into().unwrap();

        assert_eq!(got.column_names()?, want.column_names()?);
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
        let t: Value<Table> = q::decode_response(
            rt,
            &msg(&table(&["span"], &[timespan_vec(&[1_500, i64::MIN, -7])])),
        )?
        .try_into()?;
        let span = col::<Timespan>(&t, "span");
        assert_eq!(span.ty(), Type::Vector(Elem::Timespan));
        assert_eq!(span.len(), 3);
        // 0Nn is the null timespan.
        assert_eq!(
            span.iter().map(Timespan::get).collect::<Vec<_>>(),
            [Some(1_500), None, Some(-7)]
        );
        assert_eq!(span.get(1).unwrap(), Timespan::NULL);
        #[cfg(feature = "chrono")]
        assert_eq!(
            span.iter()
                .map(Option::<chrono::Duration>::try_from)
                .collect::<rayforce::Result<Vec<_>>>()?,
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
fn same_columns(a: &Value<Table>, b: &Value<Table>) {
    assert_eq!(a.column_names().unwrap(), b.column_names().unwrap());
    for (x, y) in a.columns().unwrap().iter().zip(b.columns().unwrap()) {
        assert_eq!(x.ty(), y.ty());
        assert_eq!(wire(x), wire(&y));
    }
}

/// A keyed table from a q peer is its own kind, `q::KeyedTable`, and not a
/// `Value<List>`, though the bridge decodes it as a two-item list. A list of
/// two tables made here, without the bridge's attribute, is a plain list.
#[test]
fn a_decoded_keyed_table_is_a_keyed_table_and_not_a_list() {
    Runtime::scope(|rt| {
        let kt = msg(&dict(
            table(&["k"], &[sym_vec(&["x", "y"])]),
            table(&["a"], &[long_vec(&[1, 2])]),
        ));
        let v = q::decode_response(rt, &kt)?;
        let keyed = v.downcast_ref::<q::KeyedTable>().expect("a keyed table");
        assert_eq!(keyed.keys().column_names()?, ["k"]);
        assert_eq!(keyed.values().column_names()?, ["a"]);
        assert!(v.downcast_ref::<List>().is_none());
        let err = Value::<List>::try_from(v.clone()).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type);
        assert!(err.to_string().contains("keyed table"), "{err}");

        let pair = Value::<List>::try_from([keyed.keys().into_any(), keyed.values().into_any()])?
            .into_any();
        assert!(pair.downcast_ref::<q::KeyedTable>().is_none());
        let pair: Value<List> = pair.try_into()?;
        assert_eq!(pair.len(), 2);
        Ok(())
    })
    .unwrap();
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
        let whole: Value<q::KeyedTable> = q::decode_response(rt, &kt)?.try_into()?;
        let kept: Value<q::KeyedTable> =
            q::decode_response_cols(rt, &kt, &["note", "a"])?.try_into()?;
        same_columns(&kept.keys(), &whole.keys());
        same_columns(&kept.values(), &whole.values());
        let note = kept.values().column("note")?;
        assert_eq!(note.ty(), Type::Vector(Elem::Str));
        Ok(())
    })
    .unwrap();
}

/// rayforce-q's `q_decode_cols` builds its table without the text-column step
/// `q_decode` takes (RayforceDB/rayforce-q#98), and the Rust side can only
/// convert what it gets back. A text column whose every cell is one character
/// travels as one char vector, which that table build refuses. When
/// rayforce-q fixes it, this fails: update the `decode_response_cols` docs and
/// flip the assertion.
#[test]
fn decode_response_cols_cannot_project_a_one_character_text_column() {
    Runtime::scope(|rt| {
        let m = msg(&table(
            &["seq", "c"],
            &[long_vec(&[1, 2, 3]), char_vec("abc")],
        ));
        let whole: Value<Table> = q::decode_response(rt, &m)?.try_into()?;
        let c = col::<Str>(&whole, "c");
        assert_eq!(c.ty(), Type::Vector(Elem::Str));
        assert_eq!(c.get(2)?.flatten().unwrap(), "c");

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
        let nul = err
            .get_ref()
            .and_then(|s| s.downcast_ref::<std::ffi::NulError>());
        assert!(nul.is_some(), "the NulError is wrapped: {err:?}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn decode_response_cols_without_a_table_or_names_is_decode_response() {
    Runtime::scope(|rt| {
        // Not a table: the names are ignored.
        let longs = msg(&long_vec(&[1, 2, 3]));
        let v: Value<Vector<I64>> = q::decode_response_cols(rt, &longs, &["seq"])
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(
            v.iter().map(I64::get).collect::<Vec<_>>(),
            [Some(1), Some(2), Some(3)]
        );

        // No names: every column, as `decode_response` would.
        let narrow = msg(&table(
            &["seq", "sym"],
            &[long_vec(&[1, 2]), sym_vec(&["AAPL", "MSFT"])],
        ));
        let none: &[&str] = &[];
        let t: Value<Table> = q::decode_response_cols(rt, &narrow, none)
            .unwrap()
            .try_into()
            .unwrap();
        assert_eq!(t.column_names()?, ["seq", "sym"]);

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
        // A keyed table is a two-item list underneath, but not a `Value<List>`.
        let refused = <&Value<List>>::try_from(&v).unwrap_err();
        assert_eq!(refused.code(), ErrorCode::Type, "{refused}");
        assert_eq!(
            refused.to_string(),
            "type: expected LIST, found keyed table"
        );
        let v: Value<q::KeyedTable> = v.try_into().unwrap();
        let (key, val) = (v.keys(), v.values());
        assert_eq!(key.column_names()?, ["k"]);
        assert_eq!(col::<Sym>(&key, "k").get(1)?.flatten().unwrap(), "y");
        assert_eq!(val.column_names()?, ["c", "a"]);
        assert_eq!(
            col::<F64>(&val, "c")
                .iter()
                .map(F64::get)
                .collect::<Vec<_>>(),
            [Some(0.5), Some(1.5)]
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
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert!(
            err.to_string().contains("expected response message type 2"),
            "unexpected error: {err}"
        );
        Ok(())
    })
    .unwrap();
}

/// Every refusal of `decode_response_cols` is `domain`: a message that is
/// not a whole response, and a column named twice, as a name the table
/// lacks already is.
#[test]
fn decode_response_cols_refuses_with_domain() {
    Runtime::scope(|rt| {
        let whole = msg(&wide_table());
        let mut long = whole.clone();
        long.push(0);
        let short = whole[..4].to_vec();
        for (label, m, cols) in [
            ("short", &short, &["seq"][..]),
            ("length past the header's", &long, &["seq"][..]),
            ("a column named twice", &whole, &["seq", "seq"][..]),
            ("a column the table lacks", &whole, &["nope"][..]),
        ] {
            let err = q::decode_response_cols(rt, m, cols).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{label}: {err}");
        }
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
fn connect_connects_with_every_keepalive() {
    Runtime::scope(|rt| {
        // A sub-millisecond budget is valid: it rounds up, as a timeout does.
        for keepalive in [
            Keepalive::Auto,
            Keepalive::Off,
            Keepalive::Budget(Duration::from_secs(25)),
            Keepalive::Budget(Duration::from_micros(1)),
        ] {
            let port = spawn_mock(msg(&long_vec(&[7])));
            let opts = q::ConnectOptions::default().keepalive(keepalive);
            let conn = q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts)
                .unwrap_or_else(|e| panic!("{keepalive:?}: {e}"));
            let v: Value<Vector<I64>> = conn.execute("7").unwrap().try_into().unwrap();
            assert_eq!(
                v.iter().map(I64::get).collect::<Vec<_>>(),
                [Some(7)],
                "{keepalive:?}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// Each choice reaches the socket: the first probe waits half the budget, and
/// `Auto` is the core's 60 s.
#[test]
fn a_keepalive_reaches_the_socket() {
    Runtime::scope(|rt| {
        for (keepalive, first_probe) in [
            (Keepalive::Auto, Some(30)),
            (Keepalive::Off, None),
            (Keepalive::Budget(Duration::from_secs(20)), Some(10)),
        ] {
            let port = support::wire::silent_q_peer();
            let opts = q::ConnectOptions::default().keepalive(keepalive);
            let _conn = q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts)?;
            assert_eq!(
                support::first_probe_secs(port),
                first_probe,
                "{keepalive:?}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// The timeout and the keepalive are both `int` milliseconds at the C call, so
/// swapped they would still compile. Swapped, this connect would wait out the
/// 30 s budget as its timeout instead of failing at 200 ms.
#[test]
fn connect_times_out_on_the_timeout_not_the_keepalive() {
    Runtime::scope(|rt| {
        let port = spawn_silent();
        let opts = q::ConnectOptions::default()
            .connect_timeout(Duration::from_millis(200))
            .keepalive(Keepalive::Budget(Duration::from_secs(30)));
        let started = Instant::now();
        let err = q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts)
            .expect_err("a silent peer cannot complete the handshake");
        let waited = started.elapsed();
        assert!(
            waited + Duration::from_millis(1) >= Duration::from_millis(200),
            "gave up early, after {waited:?}: {err}"
        );
        assert!(waited < Duration::from_secs(3), "took {waited:?}: {err}");
        Ok(())
    })
    .unwrap();
}

/// Nothing listens on the port, so the kernel refuses the connect: the error
/// carries the OS error. With a connect timeout, rayforce-q reads the
/// refusal with `SO_ERROR` and leaves `errno` at its non-blocking connect's
/// `EINPROGRESS`, so the cause says only that the connect failed; this fails
/// once rayforce-q stores the real error, and the guard in `connect_error`
/// can go.
#[test]
fn a_refused_connect_carries_the_os_error() {
    Runtime::scope(|rt| {
        let port = support::free_port(support::Q_PORTS);
        let addr = format!("127.0.0.1:{port}");
        for (opts, kind) in [
            (
                q::ConnectOptions::default(),
                std::io::ErrorKind::ConnectionRefused,
            ),
            (
                q::ConnectOptions::default().connect_timeout(Duration::from_secs(2)),
                std::io::ErrorKind::Other,
            ),
        ] {
            let e = q::Connection::connect(rt, &addr, &opts).expect_err("refused");
            assert_eq!(e.code(), ErrorCode::Io, "{e}");
            assert!(
                e.to_string()
                    .starts_with(&format!("io: Q: connect to {addr}: ")),
                "{e}"
            );
            assert_eq!(support::io_kind(&e), Some(kind), "{e}");
        }
        Ok(())
    })
    .unwrap();
}

/// The thread's errno set to `code`, as an earlier, unrelated call that
/// failed would leave it.
fn set_errno(code: libc::c_int) {
    #[cfg(target_os = "linux")]
    // SAFETY: no precondition; answers the calling thread's errno slot.
    let slot = unsafe { libc::__errno_location() };
    #[cfg(target_os = "macos")]
    // SAFETY: no precondition; answers the calling thread's errno slot.
    let slot = unsafe { libc::__error() };
    // SAFETY: `slot` is this thread's own errno, live while the thread is.
    unsafe { *slot = code };
}

/// rayforce-q answers a host that does not resolve with its socket code and
/// sets no errno, which glibc's getaddrinfo leaves as it found it: the cause
/// was whatever an earlier call had left there, a stale `EBADF` here, or
/// `Undefined error: 0 (os error 0)`.
#[test]
fn a_host_that_does_not_resolve_names_no_os_error() {
    Runtime::scope(|rt| {
        let addr = "no-such-host.invalid:5010";
        let opts = q::ConnectOptions::default();
        set_errno(libc::EBADF);
        let e = q::Connection::connect(rt, addr, &opts).expect_err("unresolved");
        assert_eq!(e.code(), ErrorCode::Io, "{e}");
        assert!(!e.to_string().contains("os error"), "{e}");
        assert_eq!(support::io_kind(&e), Some(std::io::ErrorKind::Other), "{e}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_refuses_a_zero_keepalive_budget() {
    Runtime::scope(|rt| {
        // `Off` already says off; a zero budget that meant it too would turn
        // keepalive off without anyone asking for that.
        let opts = q::ConnectOptions::default().keepalive(Keepalive::Budget(Duration::ZERO));
        let err = q::Connection::connect(rt, "127.0.0.1:1", &opts)
            .expect_err("a zero budget is refused before connecting");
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
fn connect_refuses_a_keepalive_budget_past_the_c_int() {
    Runtime::scope(|rt| {
        let ms = u64::try_from(i32::MAX).unwrap() + 1;
        let opts =
            q::ConnectOptions::default().keepalive(Keepalive::Budget(Duration::from_millis(ms)));
        let err = q::Connection::connect(rt, "127.0.0.1:1", &opts)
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

/// The core caps each probe's wait at 32,767 s, the longest Linux takes
/// (RayforceDB/rayforce#2587), so a budget whose half passes it is taken,
/// up to the `c_int` milliseconds the core reads.
#[test]
fn connect_takes_a_keepalive_budget_up_to_the_c_int() {
    Runtime::scope(|rt| {
        let connect = |budget: Duration| {
            let opts = q::ConnectOptions::default()
                .keepalive(Keepalive::Budget(budget))
                .connect_timeout(Duration::from_secs(2));
            q::Connection::connect(rt, "127.0.0.1:1", &opts).unwrap_err()
        };
        // 65,536 s, whose half passes 32,767 s, and the longest the core reads.
        for budget in [
            Duration::from_secs(65_536),
            Duration::from_millis(i32::MAX as u64),
        ] {
            let err = connect(budget);
            assert_eq!(
                err.code(),
                ErrorCode::Io,
                "{budget:?}: connects, then finds no peer: {err}"
            );
        }
        let err = connect(Duration::from_millis(i32::MAX as u64 + 1));
        assert_eq!(err.code(), ErrorCode::Range, "{err}");
        assert!(err.to_string().contains("keepalive budget"), "{err}");
        Ok(())
    })
    .unwrap();
}

#[test]
fn connect_refuses_a_timeout_of_zero_or_past_the_c_int() {
    Runtime::scope(|rt| {
        // The C side reads 0 as "block forever", the opposite of what a zero
        // timeout asks for; leaving the timeout unset is how to say none.
        let past = Duration::from_millis(u64::try_from(i32::MAX).unwrap() + 1);
        let set: [fn(q::ConnectOptions, Duration) -> q::ConnectOptions; 2] = [
            q::ConnectOptions::connect_timeout,
            q::ConnectOptions::request_timeout,
        ];
        for (timeout, set) in [Duration::ZERO, past]
            .into_iter()
            .flat_map(|t| set.map(|s| (t, s)))
        {
            let opts = set(q::ConnectOptions::default(), timeout);
            let err = q::Connection::connect(rt, "127.0.0.1:1", &opts)
                .expect_err("refused before connecting");
            assert_eq!(err.code(), ErrorCode::Range, "{timeout:?}: {err}");
            assert!(
                err.to_string().contains("timeout"),
                "unexpected error: {err}"
            );
        }
        Ok(())
    })
    .unwrap();
}

/// A handshake that leaves the login to the peer's `then`.
fn no_handshake(_: &mut std::net::TcpStream) -> bool {
    true
}

#[test]
fn credentials_reach_the_q_peer() {
    Runtime::scope(|rt| {
        let (tx, rx) = std::sync::mpsc::channel();
        let port = support::one_client_peer(no_handshake, move |mut sock| {
            // "user:password", the capability byte, NUL.
            let mut login = Vec::new();
            let mut byte = [0u8; 1];
            while sock.read_exact(&mut byte).is_ok() && byte[0] != 0 {
                login.push(byte[0]);
            }
            let _ = sock.write_all(&[3]);
            let _ = tx.send(login);
            support::linger(sock);
        });
        let opts = q::ConnectOptions::default().credentials("me", "secret");
        let conn = q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts)?;
        assert_eq!(rx.recv().unwrap(), b"me:secret\x03");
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
fn a_refused_q_connect_is_io() {
    Runtime::scope(|rt| {
        // A port free_port bound and let go: nothing listens there, and no
        // port-0 bind elsewhere can take it.
        let port = support::free_port(support::Q_PORTS);
        let err = q::Connection::connect(
            rt,
            &format!("127.0.0.1:{port}"),
            &q::ConnectOptions::default(),
        )
        .expect_err("nothing listens");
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
    Runtime::scope(|rt| {
        let port = support::peer(hang_up_on_login, drop);
        let opts = q::ConnectOptions::default().credentials("me", "wrong");
        let err =
            q::Connection::connect(rt, &format!("127.0.0.1:{port}"), &opts).expect_err("rejected");
        assert_eq!(err.code(), ErrorCode::Access, "{err}");
        Ok(())
    })
    .unwrap();
}
