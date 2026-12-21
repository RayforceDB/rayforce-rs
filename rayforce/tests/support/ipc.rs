//! A raw client for Rayforce's own IPC, the wire `rdb-query` speaks: a 2-byte
//! handshake, then each request a SYNC frame holding one serialized object, a
//! string atom for source text. Raw sockets on helper threads, because a
//! `ipc::Connection` needs a runtime on its thread and the one runtime a process may
//! hold is the server's. Also raw peers for an `ipc::Connection` to connect to.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::os::fd::AsRawFd;
use std::thread;
use std::time::Duration;

use rayforce_sys::unstable::ray_ipc_header_t;

const PREFIX: u32 = 0xCEFA_DEFA;
/// The size of a frame's header: prefix, version, flags, byte order, message
/// type, then the body's size.
const HEADER: usize = std::mem::size_of::<ray_ipc_header_t>();
/// The core's `RAY_SERDE_WIRE_VERSION`: 4 since core #1107, which put an
/// error's message on the wire after its code. The server drops a peer whose
/// handshake names any other version, and checks it in every frame header.
const VERSION: u8 = 4;
const ASYNC: u8 = 0;
const SYNC: u8 = 1;
const RESPONSE: u8 = 2;
const STR: i8 = -13;
const I64: i8 = -5;
const ERROR: u8 = 127;

/// What the server answered, decoded only as far as the tests read it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Reply {
    Long(i64),
    /// The error's code, `cancel` or `name` for instance.
    Error(String),
    /// Any other type, by its type byte.
    Other(i8),
}

pub(crate) fn connect(port: u16) -> TcpStream {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("the port is served");
    sock.set_nodelay(true).unwrap();
    sock.write_all(&[VERSION, 0]).unwrap();
    // The server answers with its version and whether it wants credentials.
    let mut handshake = [0u8; 2];
    sock.read_exact(&mut handshake)
        .expect("the handshake is answered");
    sock
}

pub(crate) fn send(sock: &mut TcpStream, text: &str) {
    send_payload(sock, &text_atom(text.as_bytes()));
}

/// Send `text` as an ASYNC frame, a request the server answers nothing to.
pub(crate) fn send_async(sock: &mut TcpStream, text: &str) {
    sock.write_all(&frame(ASYNC, &text_atom(text.as_bytes())))
        .unwrap();
}

/// `text` serialized as a string atom, the body of a request in source text.
fn text_atom(text: &[u8]) -> Vec<u8> {
    let mut atom = vec![STR.to_le_bytes()[0], 0];
    atom.extend_from_slice(&i64::try_from(text.len()).unwrap().to_le_bytes());
    atom.extend_from_slice(text);
    atom
}

/// Send an object as a request: `serialized` is what `Value::serialize` gave
/// on the runtime's thread, its own header included.
pub(crate) fn send_serialized(sock: &mut TcpStream, serialized: &[u8]) {
    send_payload(sock, &serialized[HEADER..]);
}

/// Send a SYNC frame around `payload`, an object's serialized body.
fn send_payload(sock: &mut TcpStream, payload: &[u8]) {
    sock.write_all(&frame(SYNC, payload)).unwrap();
}

/// A frame of type `msgtype` around `payload`, an object's serialized body.
fn frame(msgtype: u8, payload: &[u8]) -> Vec<u8> {
    let mut frame = PREFIX.to_le_bytes().to_vec();
    frame.extend_from_slice(&[VERSION, 0, 0, msgtype]);
    frame.extend_from_slice(&i64::try_from(payload.len()).unwrap().to_le_bytes());
    frame.extend_from_slice(payload);
    frame
}

/// Read one frame and return its body, the serialized object after the
/// header.
pub(crate) fn read_body(sock: &mut TcpStream) -> std::io::Result<Vec<u8>> {
    let mut header = [0u8; HEADER];
    sock.read_exact(&mut header)?;
    let size = usize::try_from(i64::from_le_bytes(header[8..].try_into().unwrap())).unwrap();
    let mut body = vec![0u8; size];
    sock.read_exact(&mut body)?;
    Ok(body)
}

/// Read one frame's header and return its flags byte.
pub(crate) fn read_flags(sock: &mut TcpStream) -> std::io::Result<u8> {
    let mut header = [0u8; HEADER];
    sock.read_exact(&mut header)?;
    Ok(header[std::mem::offset_of!(ray_ipc_header_t, flags)])
}

pub(crate) fn reply(sock: &mut TcpStream) -> Reply {
    let body = read_body(sock).expect("an answer");
    match body[0] {
        ERROR => {
            let code = &body[1..9.min(body.len())];
            let end = code.iter().position(|&b| b == 0).unwrap_or(code.len());
            Reply::Error(String::from_utf8_lossy(&code[..end]).into_owned())
        }
        b if i8::from_le_bytes([b]) == I64 => {
            Reply::Long(i64::from_le_bytes(body[2..10].try_into().unwrap()))
        }
        b => Reply::Other(i8::from_le_bytes([b])),
    }
}

/// Connect and log in with `password`, or with none, to a server that may
/// ask for one: `None` when it refused the login or asked for a password
/// and got none.
pub(crate) fn login(port: u16, password: Option<&str>) -> Option<TcpStream> {
    let mut sock = TcpStream::connect(("127.0.0.1", port)).expect("the port is served");
    sock.write_all(&[VERSION, 0]).unwrap();
    let mut handshake = [0u8; 2];
    sock.read_exact(&mut handshake).ok()?;
    if handshake[1] & 0x0f == 0x01 {
        let creds = format!(":{}\0", password?);
        let len = u8::try_from(creds.len()).unwrap();
        sock.write_all(&[len]).unwrap();
        sock.write_all(creds.as_bytes()).unwrap();
        let mut result = [0u8; 1];
        sock.read_exact(&mut result).ok()?;
        if result[0] != 0 {
            return None;
        }
    }
    Some(sock)
}

/// Connect, send one request and wait for its answer.
pub(crate) fn ask(port: u16, text: &str) -> Reply {
    ask_bytes(port, text.as_bytes())
}

/// [`ask`] with source text that need not be UTF-8.
pub(crate) fn ask_bytes(port: u16, text: &[u8]) -> Reply {
    let mut sock = connect(port);
    send_payload(&mut sock, &text_atom(text));
    reply(&mut sock)
}

/// The core's own cancel: one byte of TCP urgent data, which raises SIGURG on
/// the server while it evaluates.
pub(crate) fn cancel(sock: &TcpStream) {
    let byte = b'!';
    // SAFETY: `sock` is an open socket this borrows for the call, and the
    // buffer is the one live byte `byte`, length 1.
    let sent = unsafe { libc::send(sock.as_raw_fd(), (&raw const byte).cast(), 1, libc::MSG_OOB) };
    assert_eq!(sent, 1, "the urgent byte is sent");
}

/// Close `sock` the way a client that aborts does: with a linger of zero the
/// close sends a reset, not the orderly end of the stream.
#[expect(
    clippy::needless_pass_by_value,
    reason = "taking the socket is the point: its drop here is the close"
)]
pub(crate) fn reset(sock: TcpStream) {
    let linger = libc::linger {
        l_onoff: 1,
        l_linger: 0,
    };
    set_socket_option(&sock, libc::SO_LINGER, &linger, "the close resets");
}

/// Set `sock`'s socket-level `option` to `value`; panics with `what` if the
/// socket refuses it.
#[track_caller]
fn set_socket_option<T>(sock: &TcpStream, option: libc::c_int, value: &T, what: &str) {
    // SAFETY: an option of an open socket, set from a value of the size given.
    let set = unsafe {
        libc::setsockopt(
            sock.as_raw_fd(),
            libc::SOL_SOCKET,
            option,
            std::ptr::from_ref(value).cast(),
            libc::socklen_t::try_from(std::mem::size_of_val(value)).unwrap(),
        )
    };
    assert_eq!(set, 0, "{what}");
}

/// The server's side of the handshake: read the client's two bytes and
/// answer with `auth` as the second. False if the client hung up first or the
/// answer could not be written.
///
/// The reply echoes the client's wire version, the one byte a server of that
/// version answers with (`RAY_SERDE_WIRE_VERSION`, 4 since core #1107, was 3),
/// so a later bump does not turn this into a version-mismatch peer.
pub(crate) fn answer_handshake(sock: &mut TcpStream, auth: u8) -> bool {
    let mut hs = [0u8; 2];
    sock.read_exact(&mut hs).is_ok() && sock.write_all(&[hs[0], auth]).is_ok()
}

/// The server's side of the handshake, as a server without authentication
/// answers it ([`answer_handshake`]): 0x00, no auth required and no transport
/// capability shared, so the connection stays on TCP however the client's
/// capabilities read.
pub(crate) fn accept_handshake(sock: &mut TcpStream) -> bool {
    answer_handshake(sock, 0x00)
}

/// A [`super::peer`] that completes each client's handshake
/// ([`accept_handshake`]), then hands it to `then`. Returns the port.
pub(crate) fn handshake_peer(then: impl Fn(TcpStream) + Send + Sync + 'static) -> u16 {
    super::peer(accept_handshake, then)
}

/// A handshake peer that swallows every request without answering, until the
/// client hangs up.
pub(crate) fn silent_peer() -> u16 {
    handshake_peer(super::linger)
}

/// A handshake peer that answers every request 300 ms after it came, with the
/// number of urgent bytes that came meanwhile. It never acts on them: a server
/// without the core's out-of-band cancel, or one that ends the request before
/// it sees the cancel. `SO_OOBINLINE` puts every urgent byte in the stream,
/// where the count reads them; without it the kernel holds only the latest.
pub(crate) fn late_peer() -> u16 {
    handshake_peer(|sock| answer_late(sock, |_| {}))
}

/// A handshake peer that pushes the source `pushed` back as soon as a request
/// comes, as an ASYNC frame on the same connection. The client's server
/// evaluates it while the request that sent this one waits for the answer:
/// a request nested in the other. The test binds what `pushed` calls.
///
/// It answers once an urgent byte comes, with their count as [`late_peer`]
/// does, so the answer never overtakes the cancel the test waits for. With no
/// byte it answers 0 after [`CANCEL_WAIT`].
pub(crate) fn pushing_peer(pushed: &'static str) -> u16 {
    handshake_peer(move |sock| {
        answer(
            sock,
            |sock| {
                let _ = sock.write_all(&frame(ASYNC, &text_atom(pushed.as_bytes())));
            },
            wait_for_urgent,
        );
    })
}

/// How long a [`pushing_peer`] waits for an urgent byte before it answers
/// anyway. Far past any cancel a test expects, so only a lost one runs into it.
pub(crate) const CANCEL_WAIT: Duration = Duration::from_secs(10);

/// Wait until `sock` has something to read, an urgent byte since
/// `SO_OOBINLINE` puts it in the stream, or [`CANCEL_WAIT`] passes. Reads
/// nothing: the count after the wait does.
fn wait_for_urgent(sock: &mut TcpStream) {
    let mut fd = libc::pollfd {
        fd: sock.as_raw_fd(),
        events: libc::POLLIN | libc::POLLPRI,
        revents: 0,
    };
    let ms = libc::c_int::try_from(CANCEL_WAIT.as_millis()).unwrap();
    // SAFETY: one pollfd of an open socket, which poll only reads and marks.
    unsafe { libc::poll(&raw mut fd, 1, ms) };
}

/// [`late_peer`]'s side of a connection: `first` acts on each request as it
/// comes, and the answer follows 300 ms later.
fn answer_late(sock: TcpStream, first: impl Fn(&mut TcpStream)) {
    answer(sock, first, |_| thread::sleep(Duration::from_millis(300)));
}

/// A counting peer's side of a connection: `first` acts on each request as
/// it comes, then `wait` holds the answer, the number of urgent bytes that
/// came meanwhile.
fn answer(mut sock: TcpStream, first: impl Fn(&mut TcpStream), wait: impl Fn(&mut TcpStream)) {
    let on: libc::c_int = 1;
    set_socket_option(&sock, libc::SO_OOBINLINE, &on, "urgent bytes go inline");
    while read_body(&mut sock).is_ok() {
        first(&mut sock);
        wait(&mut sock);
        // A read stops at the urgent mark, so one read can come back a
        // byte short: read until nothing is left.
        sock.set_nonblocking(true).unwrap();
        let mut urgent = 0;
        while let Ok(n @ 1..) = sock.read(&mut [0u8; 64]) {
            urgent += n;
        }
        sock.set_nonblocking(false).unwrap();
        let mut count = vec![I64.to_le_bytes()[0], 0];
        count.extend_from_slice(&i64::try_from(urgent).unwrap().to_le_bytes());
        if sock.write_all(&frame(RESPONSE, &count)).is_err() {
            return;
        }
    }
}
