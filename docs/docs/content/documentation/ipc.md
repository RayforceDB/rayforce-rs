# :material-network: IPC — Inter-Process Communication

`rayforce` speaks two wire protocols over TCP. `rayforce::ipc` is RayforceDB's
native IPC: a client that runs queries on a RayforceDB server and exchanges
`Value`s with it, and a guarded server of your own. `rayforce::q` is the q
wire: a client for kdb+ and other q peers, a subscriber for a tickerplant's
pushes, and a q listener. The API reference for each is on docs.rs:
[`rayforce::ipc`](https://docs.rs/rayforce/2/rayforce/ipc/index.html) and
[`rayforce::q`](https://docs.rs/rayforce/2/rayforce/q/index.html).

/// note | Assume a live runtime
```rust
use rayforce::{ipc, Runtime, Value};
// every snippet below runs inside:
Runtime::scope(|rt| {
    // …
#   Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```
///

## :material-server: Running a server

The client connects to a RayforceDB server process. Start one by running the
`rayforce` binary in server mode with `-p PORT`:

```sh
rayforce -p 5000
```

The server now listens for IPC connections on port `5000`.

!!! info "Serving from Rust"
    `poll.ipc().serve(addr, &opts)` serves this wire from a runtime, with a
    budget on each request; see [Serving IPC](#serving-ipc) below. The **Q**
    listener is there too: `poll.q().serve(addr, &opts)` makes a runtime accept
    q peers, answer what they send synchronously and dispatch what they push,
    which is what the `rayforce -q` binary does. See [Serving the Q wire](#serving-the-q-wire)
    below.

## :material-lan-connect: Connecting

Open a connection with `ipc::Connection::connect(rt, addr, &opts)`. The
address is `HOST:PORT`: an IPv4 address, an IPv6 one in brackets
(`[::1]:5000`), or a host name, which the core resolves, trying each address
in turn. The `ipc::ConnectOptions` say what goes with it beyond the address. The default is
no credentials, the core's 5 s to connect and no limit on a request; chain what
you need. The call returns `Result<ipc::Connection>`, so a failed connection is
an error you handle.

```rust no_run
use rayforce::{ipc, Runtime};
use std::time::Duration;
Runtime::scope(|rt| {
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

    // A server started with a password, a shorter connect timeout, and a
    // deadline on every request.
    let opts = ipc::ConnectOptions::default()
        .credentials("me", "secret")
        .connect_timeout(Duration::from_secs(1))
        .request_timeout(Duration::from_secs(30));
    let authed = ipc::Connection::connect(rt, "127.0.0.1:5001", &opts)?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

The connect timeout bounds the connect and the handshake. The request timeout
is the deadline of every request sent without one of its own, as
[below](#bounding-a-request). `Duration::ZERO` is refused for either with
`ErrorCode::Range`, as is one past `i32::MAX` milliseconds, and one under a
millisecond rounds up to 1 ms. A server that vanishes without closing is
found dead after about 60 s, or after the budget a `keepalive` sets: see
[A peer that goes silent](#subscribing-to-a-push-feed).

A failure names its cause rather than reporting "failed", and its code sorts
it, so a `match` on `err.code()` tells them apart without reading the text:

| Code | Message ends with | What happened |
| --- | --- | --- |
| `Io` | `connection refused` | Nothing is listening on the port |
| `Io` | `timed out` | No answer within the timeout, 5 s unless the options set one — including from a server that is up but busy inside a long evaluation |
| `Io` | an OS error, e.g. `No route to host (os error 113)` | Anything else the socket layer reported, which `err.get_ref()` returns; a host that fails to resolve arrives here |
| `Io` | `handshake cut short` | The server closed the connection before the handshake finished |
| `Io` | `unexpected handshake reply` | The server answered the handshake with a reply this client does not know |
| `Io` | `transport not available on this link`, `transport upgrade failed` | The transport policy names one the link cannot take, or moving off TCP failed midway |
| `Access` | `server requires authentication` | The server requires credentials and the options carry none |
| `Access` | `authentication failed` | The server rejected the credentials |
| `Version` | `wire version mismatch` | The peer speaks a serialization version this build would misparse |
| `Range` | `user:password too long` | `user:password` is past the 254 bytes the handshake carries, checked when the server asks for credentials |
| `Range` | `a connect timeout must be greater than zero`, `… is past the 2147483647 ms the core takes` | A timeout is zero, or too long for the core |
| `Domain` | `… which should be HOST:PORT` | The address has no host, or no port from 1 to 65535 |
| `Domain` | `host contains NUL`, `user contains NUL`, `password contains NUL` | A NUL byte in the host, the user or the password |
| `Other` | `the runtime's event loop is closed` | The runtime is tearing down |
| `Limit` | `out of memory or connections` | The core ran out of memory, or the poll took no more connections |

A q connection, `q::Connection::connect(rt, addr, &opts)`, takes the same
address and
`q::ConnectOptions`, with the same methods, and answers the
same way: `Io` when its socket fails or the connect times out, and `Access`
when the login fails, which rayforce-q also reports for a peer that hangs up
during the login. Its connect timeout bounds the connect and the login, and
its request timeout every request on the connection; without them q waits as
long as it takes.

The connection is **closed on drop** — when the `ipc::Connection` goes out of scope the
socket is released. You can also close it explicitly with `client.close()`.
`q::Connection` and `q::Subscription` have the same `execute`, `send` and
`close`, so moving between the protocols changes the import, not the calls.

## :material-database-search: Executing queries

`execute(query)` sends a Rayfall source string to the server, runs it there, and
returns the result as a `Value`.

```rust no_run
use rayforce::types::{Vector, I64};
use rayforce::{ipc, Runtime, Value};
Runtime::scope(|rt| {
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

    // A scalar result.
    let sum = client.execute("(+ 1 2)")?;
    assert_eq!(i64::try_from(&sum)?, 3);

    // A vector result: narrow it to its kind, then read it back zero-copy.
    let v: Value<Vector<I64>> = client.execute("(til 5)")?.try_into()?;
    assert_eq!(v.iter().map(I64::get).collect::<Vec<_>>(), [Some(0), Some(1), Some(2), Some(3), Some(4)]);
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Server-side errors come back as a `Result::Err`:

```rust no_run
use rayforce::{ipc, Runtime};
Runtime::scope(|rt| {
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

    assert!(client.execute("(undefined_symbol_xyz)").is_err());
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-send: Sending values

To send a `Value` (rather than a source string), use `send`. It transmits the
value to the server, waits for the response, and returns it as a `Value`:

```rust no_run
use rayforce::types::{Vector, I64};
use rayforce::{ipc, Runtime, Value};
Runtime::scope(|rt| {
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

    let payload = Value::<Vector<I64>>::try_from([1i64, 2, 3])?;
    let reply = client.send(&payload)?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

### :material-timer-outline: Bounding a request

`execute` and `send` wait until the connection's request timeout, and as long
as the server takes without one. To give up after a deadline of the call's
own, use `execute_timeout` or `send_timeout` with a `Duration`. The deadline
covers sending the request and waiting for the answer. A request the server
pushes to the client meanwhile runs to its end first, so a server that keeps
pushing can hold the call past it:

```rust no_run
use rayforce::{ipc, ErrorCode, Runtime};
use std::time::Duration;
Runtime::scope(|rt| {
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

    match client.execute_timeout("(+ 1 2)", Duration::from_secs(2)) {
        Ok(v) => println!("{}", i64::try_from(&v)?),
        Err(e) if e.code() == ErrorCode::Io => println!("gave up: {e}"),
        Err(e) => return Err(e),
    }
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

When the deadline passes, the server is asked to cancel the query, as with
Ctrl-C, and **the connection is closed**. A reply carries no request id, so a
late one would otherwise be read as the answer to your next request. Every later
call on that client fails straight away with the same `ErrorCode::Io`; connect
again to carry on. The same goes for a server that goes away, whether a request
or the event loop notices.
An error the server *answers* with, such as an unknown symbol, leaves the
connection open.

The timeout is rounded up to whole milliseconds. `Duration::ZERO` is refused
with `ErrorCode::Range`, because the core would read a zero timeout as no
deadline at all.

### :material-send-outline: Fire and forget

For fire-and-forget messages where you do not need a reply, `send_async` sends a
value and waits for no answer. It has no deadline: a server that has stopped
reading holds it once the buffers between are full.

```rust no_run
use rayforce::text::sym;
use rayforce::{ipc, Runtime, Value};
Runtime::scope(|rt| {
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

    client.send_async(&Value::try_from(sym("ping"))?)?;   // returns () on success
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

## :material-code-tags: A full example

```rust no_run
use rayforce::{ipc, Runtime};

fn main() -> rayforce::Result<()> {
    Runtime::scope(|rt| {
        // Connect to a server started with: rayforce -p 5000
        let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &ipc::ConnectOptions::default())?;

        // Run a query remotely.
        let result = client.execute("(+ 1 2)")?;
        println!("server says: {}", i64::try_from(&result)?);

        // The connection closes automatically when `client` is dropped.
        Ok(())
    })
}
```

## :material-rss: Subscribing to a push feed

`ipc::Connection` and `q::Connection` are both request/response: you ask, the server
answers. A *subscription* inverts that — you ask once, and the peer pushes for
the rest of the day. The blocking clients cannot express it, because a frame the
peer pushes unsolicited would be read as the answer to your next call.

The fix is to give the socket to the event loop. `Poll` is that loop; attaching
a connection to it means the loop owns the reads and routes each frame by
message type — a response wakes the call parked on it, and anything else is
dispatched to the function the publisher named. You bind that name.

```rust no_run
use std::time::Duration;
use rayforce::{env, q, Poll, Runtime, Value};

// The push handler. A q tickerplant sends `(`upd;`trade;tbl)` — two
// arguments — while a dict-form publisher sends `(`upd;dict)` — one. Binding
// it *vary* is what lets one build serve both: a fixed arity does not error,
// it silently drops every frame from the other kind of peer.
struct OnUpd;

impl env::VaryFn for OnUpd {
    fn call(_rt: &Runtime, args: &[Value]) -> rayforce::Result<Value> {
        println!("batch with {} argument(s)", args.len());
        Ok(Value::null())    // an async push expects no reply
    }
}

fn main() -> rayforce::Result<()> {
    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        rt.bind_vary::<OnUpd>("upd")?;

        let sub = q::Connection::connect(rt, "127.0.0.1:5010", &q::ConnectOptions::default())?
            .attach(&poll)?;
        sub.execute(".u.sub[`trade;`]")?;

        // A disconnect is not an error and does not interrupt the loop: the
        // peer simply stops resolving. Slice the loop and check between slices,
        // or a process whose connection was reaped sits there looking healthy
        // while receiving nothing.
        while sub.is_alive() {
            poll.run_for(Duration::from_millis(200))?;   // `on_upd` fires from inside here
        }
        println!("peer disconnected");
        Ok(())
    })
}
```

Once the peer is gone, `send` and `execute` on the subscription fail with
`ErrorCode::Io`, as an `ipc::Connection`'s calls do; connect and attach again to carry
on. A send whose answer has not come by the request timeout the connection was
opened with closes it, and fails with `ErrorCode::Io` too. A handler the send
dispatches meanwhile runs to its end first, and an answer that has come by then
still counts.

/// note | A peer that goes silent

`is_alive()` turns false when the peer closes. A peer that vanishes without
closing, such as a VPN tunnel reaped with no FIN, sends nothing to notice,
so the kernel's keepalive probes it instead. `connect` arms it at the
core's 60 s default, on either wire. To notice sooner, connect with a budget:

```rust no_run
# use std::time::Duration;
# use rayforce::{q::{self, Keepalive}, Runtime};
# Runtime::scope(|rt| {
let opts = q::ConnectOptions::default().keepalive(Keepalive::Budget(Duration::from_secs(25)));
let conn = q::Connection::connect(rt, "127.0.0.1:5010", &opts)?;
# Ok(())
# }).unwrap();
```

`ipc::ConnectOptions::keepalive` takes the same `Keepalive`. The budget is
roughly when a silent peer counts as dead. On Linux it can be up to one probe
interval late, because the kernel acts on a probe tick. The probes' waits are bounded at both ends. Each waits at most 32,767 s, the
longest Linux takes, on every platform
([RayforceDB/rayforce#2587](https://github.com/RayforceDB/rayforce/issues/2587)),
so from a budget of about 18.2 hours a silent peer is found dead before the
budget runs out. Under 6 s the probes go 1 s apart, and under 2 s the first
one waits 1 s too. A short budget still limits every acknowledgement, so one
of 500 ms fails a live peer that takes longer than that to acknowledge.
`connect` refuses a zero budget and one past `i32::MAX` milliseconds, about
24.8 days, with `ErrorCode::Range`.
///

/// note | A handler is a type, not a closure

The core takes a bare C function pointer with no user-data argument, so
there is nowhere to put a closure's captures. Binding a *type* sidesteps
that — each handler gets its own monomorphized trampoline, so the function
address carries the identity a data pointer normally would. State a handler
needs lives in a `static` or a `thread_local!`.

A handler must not hold a `RefCell` borrow of that state across an engine
call: an eval, a global set or a send can run handlers again before it
returns, this one included, and the nested borrow panics. Take what the state
gives inside the borrow, let it end, then call the engine. The
[`env` module documentation](https://docs.rs/rayforce/2/rayforce/env/index.html)
shows the shape.

The trampoline owns what is easy to get wrong: it lends the argument
array as a `&[Value]` without taking ownership, hands the handler the
runtime token, and catches a panic before it can unwind into C, failing
the call with an error that names the handler. So one malformed frame cannot
wedge the stream, and implementors write ordinary safe Rust.
///

/// note | A pushed message's handler error

A frame the peer pushes has no caller waiting for the answer, so the error a
handler returns for it, or the panic it fails with, reaches no one: the core
frees it. On the native wire the core's query log, `(.sys.querylog)`, keeps its
code, not its message, once `(.sys.querylog.enable 1)` turns the log on. While
an `ipc::Server` is up, the core also prints the code on stderr. On the q wire
its only trace is one line on stderr
([RayforceDB/rayforce-q#58](https://github.com/RayforceDB/rayforce-q/issues/58),
[RayforceDB/rayforce-q#69](https://github.com/RayforceDB/rayforce-q/issues/69)).
A request an `ipc::Server` serves keeps it in the request log, once
`ServeOptions::request_log(n)` turns the log on, where `end.error()` gives it.
On the q wire and on a client connection nothing does: catch the failure inside
the handler, and record it there.
///

/// note | A handler never runs in parallel

A handler runs on the scope's thread, one call at a time, `pmap`'s calls
included. The core's `pmap` runs on its worker threads only the builtins it
registered itself, so a handler bound under a builtin's name, such as
`upper`, runs as `map` does
([RayforceDB/rayforce#2577](https://github.com/RayforceDB/rayforce/issues/2577)).
///

/// note | Teardown order

Closing a selector releases engine objects held for it, so it has to happen
while the runtime is alive. The runtime's teardown closes the loop first,
every selector with it, whatever handles exist. A `Subscription` keeps a
clone of its `Poll`, not a borrow, so it can sit in a struct beside the
`Poll` or in a `thread_local!`; one that outlives the loop refuses every call,
and dropping it closes nothing.

The scope keeps the handles on its thread. The loop belongs to the `Runtime`,
and both `Poll` and `Subscription` are `!Send`, so `Runtime::scope`'s bound
refuses to let either leave the closure. What closes when, and what a
`Poll` does once its loop is closed, is under *Teardown* in the
[`Runtime::scope` documentation](https://docs.rs/rayforce/2/rayforce/struct.Runtime.html#method.scope).
///

## :material-arrow-right: See also

- [:material-swap-horizontal: Serialization](serialization.md) — the same wire
  format used by IPC, available directly via `Value::serialize` /
  `Value::deserialize`.
- `q::decode_response` — decode a Q message your own transport already read,
  when you want the socket in a separate thread rather than on the event loop.
- `q::decode_response_cols` — the same, keeping only the named columns of a
  table. The others are skipped without being built, so a wide table costs
  only the columns you keep.

## :material-server-network: Serving the Q wire

!!! warning "Anyone who can reach the port can run code"
    A server listens on the address it is given, and `0.0.0.0` is every
    interface. With no password set, any client that connects can evaluate
    code in your runtime. Keep the port behind a firewall, or require a
    password with `ServeOptions::password`. `ServeOptions::read_only` narrows
    what a client may run, but a read-only client still reads and queries.

`poll.q().serve(addr, &q::ServeOptions::default())` registers a Q-protocol
listener on the runtime's event loop. The address is what std's
`TcpListener::bind` takes, `"127.0.0.1:5010"` or `("0.0.0.0", 5010)`, tried
the same way: each address it resolves to in turn. Each peer that connects is
served for as long as the loop runs: a string
sent synchronously is evaluated as Rayfall and answered, and a call pushed
asynchronously, `(upd; payload)`, is dispatched to whatever `upd` names in the
global environment, a function defined in Rayfall or one bound with
`rt.bind_vary`. That is an RDB a q publisher can write into:

```rust no_run
use std::time::Duration;
use rayforce::{q, Runtime};

Runtime::scope(|rt| {
    rt.eval("(set upd (fn [p] (set last p)))")?;
    let poll = rt.poll()?;
    let _listener = poll.q().serve("127.0.0.1:5010", &q::ServeOptions::default())?;
    loop {
        poll.run_for(Duration::from_millis(200))?;   // peers are accepted and served in here
    }
})?;
# Ok::<(), rayforce::Error>(())
```

The `q::Listener` is a handle, not an owner: the socket belongs to the poll and
closes with the runtime, and dropping the handle does not stop serving.
`local_addr()` is the address it is bound to. An IPv6 address, `[::1]:5010`,
is served as on the native wire. Port 0 is not served yet, and is refused with
`ErrorCode::Nyi`, as rayforce-q refuses it
([RayforceDB/rayforce-q#80](https://github.com/RayforceDB/rayforce-q/issues/80)),
so pick the port yourself.

Every runtime has rayforce-q's own `.q.*` verbs, as its binary does: `.q.on`
installs a hook for the q frames of every connection, inbound or attached, and
`.q.handle`, `.q.post` and `.q.dispatch_sync` work as rayforce-q's README
describes. The exception is a runtime that ends with an inbound q connection
still open. Its `'close` hook sees `(.q.handle)` as -1 and cannot `.q.post`,
so it should use the handle it gets as its argument. A hook takes the request
as data in place of evaluating it:

```rust no_run
use std::time::Duration;
use rayforce::{q, Runtime};

Runtime::scope(|rt| {
    rt.eval("(set seen (table [head n] (list ['none] [0])))")?;
    rt.eval("(.q.on 'async (fn [r] (insert 'seen (list (first r) (count r)))))")?;
    let poll = rt.poll()?;
    let opts = q::ServeOptions::default().password("secret").read_only(true);
    let _listener = poll.q().serve("127.0.0.1:5010", &opts)?;
    loop {
        poll.run_for(Duration::from_millis(200))?;
    }
})?;
# Ok::<(), rayforce::Error>(())
```

`ipc::ServeOptions::read_only`'s documentation has a table of what a
read-only peer may do on each wire, and says what a hook has to check.

/// note | Who has which password and read-only setting

A native server has its own password and its own `read_only`. The q servers of
a runtime share one of each: the first sets them, and a later one that asks
for another is refused with `ErrorCode::Nyi` until rayforce-q keeps them per
server
([RayforceDB/rayforce-q#80](https://github.com/RayforceDB/rayforce-q/issues/80)).
So one runtime can take writes from a q publisher and serve native clients
read-only, each with a password of its own:

```rust no_run
use rayforce::{ipc, q, Runtime};
Runtime::scope(|rt| {
    let poll = rt.poll()?;
    let writers = q::ServeOptions::default().password("publisher");
    let _feed = poll.q().serve("127.0.0.1:5010", &writers)?;
    let readers = ipc::ServeOptions::default().password("reader").read_only(true);
    let _server = poll.ipc().serve("0.0.0.0:5000", &readers)?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

A server's `read_only` also reaches the connections the runtime opens after
it, an `ipc::Connection`, an attached q connection, and Rayfall's `.ipc.open`
and `.q.connect`: there it restricts what the peer pushes back. The
[`ipc::Wire::serve` documentation](https://docs.rs/rayforce/2/rayforce/ipc/struct.Wire.html#connections-out-of-the-runtime)
has a table of what one that sets no `read_only` of its own takes. So with the
two servers above, a connection that has to be read-only asks for it.

A port a script opens with `.sys.listen` follows the same table, for its
password too, and at each client it accepts: a server served later with no
password, or a writable one, can open that port up. Open it after the last
server. A password and role of its own for such a port, and for a dialled
connection, is
[RayforceDB/rayforce#3483](https://github.com/RayforceDB/rayforce/issues/3483).

A connection sets its own, which protects the program from what its peer
pushes, whether the runtime serves or not:

```rust no_run
use rayforce::{ipc, q, Runtime};
Runtime::scope(|rt| {
    // What this server pushes back runs read-only.
    let opts = ipc::ConnectOptions::default().read_only(true);
    let client = ipc::Connection::connect(rt, "127.0.0.1:5000", &opts)?;
    // So does what this tickerplant pushes, from `attach` on.
    let opts = q::ConnectOptions::default().read_only(true);
    let feed = q::Connection::connect(rt, "127.0.0.1:5010", &opts)?.attach(&rt.poll()?)?;
    Ok(())
})?;
# Ok::<(), rayforce::Error>(())
```

Each connection keeps the setting it asked for, and the runtime's servers
and other connections keep theirs. A q connection takes it at `attach`,
where its pushes start to run.

`serve` checks the password as the core would, before anything listens: an
empty one, which the core reads as none, and one holding a NUL are refused
with `ErrorCode::Domain`, and one past the 253 bytes a client can send with
`ErrorCode::Range`. The crate wipes its copies of it, as it does a connect
password, and the core clears its own: each login once it is checked, a native
server's copy once its listener is closed and no login on it is pending, and
the runtime's copy when the loop closes
([RayforceDB/rayforce#2589](https://github.com/RayforceDB/rayforce/issues/2589)).
///

## :material-shield-check: Serving IPC

!!! warning "Anyone who can reach the port can run code"
    A server listens on the address it is given, and `0.0.0.0` is every
    interface. With no password set, any client that connects can evaluate
    code in your runtime. Keep the port behind a firewall, or require a
    password with `ServeOptions::password`. `ServeOptions::read_only` narrows
    what a client may run, but a read-only client still reads and queries.

`poll.ipc().serve(addr, &opts)` serves the native IPC, the wire `rayforce -p`
serves and `ipc::Connection` speaks, from a runtime, with every request
guarded. The server
evaluates one request at a time, so a request that runs for minutes holds every
other client for minutes. The guard cancels a request that runs past the budget,
or a sync one whose client has closed its connection. An async write, sent with
no answer awaited, runs to its end after its client hangs up; the budget still
bounds it. A client's own cancel works as before.

```rust no_run
use std::time::Duration;
use rayforce::{ipc, Runtime};

Runtime::scope(|rt| {
    let poll = rt.poll()?;
    let opts = ipc::ServeOptions::default()
        .budget(Duration::from_secs(10))
        .request_log(4096); // as many ends as the core's own .sys.querylog keeps
    let ipc = poll.ipc().serve("127.0.0.1:5011", &opts)?;
    loop {
        poll.run_for(Duration::from_millis(100))?;   // requests are served in here
        for end in ipc.drain() {
            println!("{:?} in {:?}: {}", end.ended, end.duration, end.text.to_string_lossy());
        }
    }
})?;
# Ok::<(), rayforce::Error>(())
```

`request_log(cap)` keeps the ends of the last `cap` requests; without it, or
with 0, the server keeps none, and formats no request's text. `drain` hands back
each request that ended since the last call and the log still holds: its text,
in full, where the core's own query log keeps the first 256 bytes; how long it
was evaluated; and whether it was `Answered`, `Failed` with the core's error,
which `end.error()` gives with its message, or `Cancelled` by the budget, a hangup or its client. Once the log is full, each
new end pushes out the oldest, and `dropped()` counts them; drain at least as
often as `cap` requests end to see each one. The Q wire has no request log.

- Nothing on the Q wire goes through the guard, so a writer there is never
  cancelled. It still waits: for the request being evaluated, and for any other
  queued ahead of it, because the core takes what is ready on the two wires in
  an order of its own. Each wait is at most a budget.
- The guard works through the core's `.ipc.on.sync` and `.ipc.on.async` hooks,
  which are one per process, so a second IPC server is refused. They are
  globals a client can redefine, so a server that holds the budget against its
  clients serves them read-only, with `ServeOptions::default().read_only(true)`.
  The core then answers `access` to a client's `set` or `del` of a hook, and
  to any other builtin it marks restricted, and `drain` hands back such a
  request as `Failed(ErrorCode::Access)`.
  `ipc::ServeOptions::read_only`'s documentation has a table of what read-only
  mode does on each wire.
- `server.close()` stops accepting: the port is free again, and a client
  already accepted is still served, under the guard, until the runtime ends.
  The guard is one per process, so the runtime cannot serve native IPC again
  before then. Dropping the `ipc::Server` instead stops the guard, not the
  serving: the socket then closes only with the runtime, as the Q listener's
  does.
- Only a client's request is guarded. A hook the embedding calls itself, from
  its own eval, a timer or a handler on the Q wire, runs to its end with no
  budget, and `drain` does not report it.
- A sync request that closes its own connection, `.ipc.close` of
  `.ipc.handle`, keeps it open until the request ends; the client sees the
  close then.
- The address is taken as the Q listener takes it. Port 0 binds a port the
  kernel picks, which `local_addr()` reports. An IPv6 address, `[::1]:5000`,
  serves IPv6 alone, `[::]` too
  ([RayforceDB/rayforce#2600](https://github.com/RayforceDB/rayforce/issues/2600)).
- A zero budget, which would cancel every request, is refused with
  `ErrorCode::Range`. A port another socket holds on the same address, or
  on `0.0.0.0` against `127.0.0.1`, is refused with `ErrorCode::Io`.
