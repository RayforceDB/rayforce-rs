//! Q wire-format builders and a frame reader, so a test can be either side of
//! the protocol on a raw socket: the publisher a `Subscription` listens to, or
//! the client a `q::Listener` serves. No `q` binary and no `rayforce -q` needed.

use std::io::{Read, Write};
use std::net::TcpStream;

use super::{linger, peer};

pub(crate) const ASYNC: u8 = 0;
pub(crate) const SYNC: u8 = 1;
pub(crate) const RESPONSE: u8 = 2;

/// Symbol atom: type -11, NUL-terminated name.
pub(crate) fn sym_atom(s: &str) -> Vec<u8> {
    let mut b = vec![(-11i8).to_le_bytes()[0]];
    b.extend_from_slice(s.as_bytes());
    b.push(0);
    b
}

/// Long atom: type -7, eight little-endian bytes.
pub(crate) fn long_atom(v: i64) -> Vec<u8> {
    let mut b = vec![(-7i8).to_le_bytes()[0]];
    b.extend_from_slice(&v.to_le_bytes());
    b
}

/// Symbol vector: type 11, attrs, int32 len, NUL-terminated names.
pub(crate) fn sym_vec(syms: &[&str]) -> Vec<u8> {
    let mut b = vec![11u8, 0u8];
    b.extend_from_slice(&i32::try_from(syms.len()).unwrap().to_le_bytes());
    for s in syms {
        b.extend_from_slice(s.as_bytes());
        b.push(0);
    }
    b
}

/// Long (i64) vector: type 7, attrs, int32 len, data.
pub(crate) fn long_vec(vals: &[i64]) -> Vec<u8> {
    let mut b = vec![7u8, 0u8];
    b.extend_from_slice(&i32::try_from(vals.len()).unwrap().to_le_bytes());
    for v in vals {
        b.extend_from_slice(&v.to_le_bytes());
    }
    b
}

/// Char vector: type 10, attrs, int32 len, bytes. What a peer sends to have a
/// string evaluated.
pub(crate) fn char_vec(s: &str) -> Vec<u8> {
    let mut b = vec![10u8, 0u8];
    b.extend_from_slice(&i32::try_from(s.len()).unwrap().to_le_bytes());
    b.extend_from_slice(s.as_bytes());
    b
}

/// General list: type 0, attrs, int32 len, then the elements.
pub(crate) fn list(items: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![0u8, 0u8];
    b.extend_from_slice(&i32::try_from(items.len()).unwrap().to_le_bytes());
    for it in items {
        b.extend_from_slice(it);
    }
    b
}

/// Dictionary: type 99, keys object, values object.
pub(crate) fn dict(keys: Vec<u8>, vals: Vec<u8>) -> Vec<u8> {
    let mut b = vec![99u8];
    b.extend(keys);
    b.extend(vals);
    b
}

/// Table: type 98, attrs, then a dict from the column names to a general list
/// of the columns.
pub(crate) fn table(names: &[&str], cols: &[Vec<u8>]) -> Vec<u8> {
    let mut b = vec![98u8, 0u8];
    b.extend(dict(sym_vec(names), list(cols)));
    b
}

/// Wrap a serialized object in the 8-byte Q wire header.
pub(crate) fn frame(msgtype: u8, body: &[u8]) -> Vec<u8> {
    let size = u32::try_from(8 + body.len()).unwrap();
    let mut b = vec![1u8, msgtype, 0u8, 0u8]; // little-endian, uncompressed
    b.extend_from_slice(&size.to_le_bytes());
    b.extend_from_slice(body);
    b
}

/// The server's side of the q handshake: read the client's
/// "user:pass" + capability + NUL (just {0x03, 0x00} when anonymous) and
/// accept it with capability 3. False if the client hung up first or the
/// answer could not be written.
pub(crate) fn q_login(sock: &mut TcpStream) -> bool {
    let mut byte = [0u8; 1];
    loop {
        if sock.read_exact(&mut byte).is_err() {
            return false;
        }
        if byte[0] == 0 {
            return sock.write_all(&[3u8]).is_ok();
        }
    }
}

/// Log in to the q listener on `port` with `password`, or anonymously:
/// `None` when it refused the login, which it does by hanging up.
pub(crate) fn q_client_login(port: u16, password: Option<&str>) -> Option<TcpStream> {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("the port is served");
    let login = format!(
        "me{}\u{3}\0",
        password.map(|p| format!(":{p}")).unwrap_or_default()
    );
    sock.write_all(login.as_bytes()).unwrap();
    let mut cap = [0u8; 1];
    sock.read_exact(&mut cap).ok()?;
    Some(sock)
}

/// A [`peer`] that logs each q client in ([`q_login`]), then hands it to
/// `then`. Returns the port.
pub(crate) fn q_peer(then: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    peer(q_login, then)
}

/// A q peer that logs each client in and then never answers.
pub(crate) fn silent_q_peer() -> u16 {
    q_peer(linger)
}

/// Read one complete wire message and return its type byte and body, or
/// `None` if the peer hung up first.
pub(crate) fn read_frame(sock: &mut TcpStream) -> Option<(u8, Vec<u8>)> {
    let mut hdr = [0u8; 8];
    sock.read_exact(&mut hdr).ok()?;
    let size = u32::from_le_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]) as usize;
    let mut body = vec![0u8; size.saturating_sub(8)];
    sock.read_exact(&mut body).ok()?;
    Some((hdr[1], body))
}

/// Read one complete wire message and discard it. False if the peer hung up.
pub(crate) fn drain_one(sock: &mut TcpStream) -> bool {
    read_frame(sock).is_some()
}

/// Read the client's first request and answer it with `reply`, a whole wire
/// message. False if the client hung up before asking or the answer could not
/// be written.
pub(crate) fn answer_first(sock: &mut TcpStream, reply: &[u8]) -> bool {
    drain_one(sock) && sock.write_all(reply).is_ok()
}
