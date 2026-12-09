# feat(ipc)!: one module per protocol, one connect with options, handles without lifetimes

## Problem Statement

The crate speaks two wire protocols: Rayforce's own IPC, and the q protocol to a **q peer**. Their Rust types grew
apart.

- **Paths.** `q` is a public module whose types are also re-exported at the crate root, so the same type has two paths
  and the tests use both. The native client, `TcpClient`, is named after its transport, while the q one,
  `q::QConnection`, repeats its module's name.
- **Connecting.**
  - The native client takes `connect(host, port, user, password)`, where empty strings mean "no credentials". That
    sentinel makes the core's "server requires authentication" error unreachable. The timeout is fixed at 0, which
    the core reads as its 5 s default.
  - The q client has three entry points: `connect`, `connect_with(.., timeout_ms: i32)` and
    `connect_opts(.., &ConnectOpts)`.
  - `ConnectOpts` has public fields borrowing the credentials, and its derived `Debug` prints the password.
  - The two protocols read a zero timeout differently. The native core treats zero or less as its 5 s default; q
    treats zero as "block". The crate refuses a q zero today but passes a native one through.
- **Lifetimes.** `Subscription<'p>`, `QListener<'p>`, `ServeIpc<'p>` and `IpcServer<'p>` borrow the **Event loop**
  handle, `Poll`. A struct can't hold a `Poll` together with a subscription made from it, and keeping a subscription
  in a `thread_local!` needs a `Box::leak`. The borrow adds no safety. The **Runtime** closes its **Event loop** at
  teardown whatever borrows exist, and every call already checks that the loop is open.
- **Asymmetry.** The native client and `Subscription` have `close(self)`; `QConnection` has none.
- **Framing.** `q::encode` returns a sync frame. To send an async one, the caller patches byte 1 of the frame by hand.
- **Integers for time.** `Poll::run_for` takes milliseconds as an `i32`, negative meaning "forever", and returns an
  exit code nobody reads. `Poll::exit` and `QListener::selector_id` have no callers outside the crate.
- **Test seam in the API.** The server's request-budget watcher takes an injectable `Clock` that only one test
  uses. Once the core enforces a **Request budget** itself (#89), the watcher and its clock go away.
- **Debug output.** The connection and server types implement no `Debug`, and the one options type that does prints
  the password.

## Solution

- **One module per protocol.** `rayforce::ipc` holds the native IPC types and `rayforce::q` the q-protocol types.
  Neither is re-exported at the crate root.
- **Names.** Each connection type is called `Connection` inside its module, the word the core uses
  (`ray_ipc_connect` "opens a connection"). `q::QListener` becomes `q::Listener`, `IpcServer` becomes `ipc::Server`
  and `ServeIpc` becomes `ipc::ServerBuilder`. `Subscription`, `send_async`, `By`, `Ended` and `RequestEnd` keep their
  names.
- **One way to connect.** Each module has a single `connect(rt, host, port, &ConnectOptions)`. `ConnectOptions`
  defaults to "no credentials, the protocol's default timeout, the default keepalive", and you set what you need by
  chaining.
- **Timeouts are `Duration`s, checked once.** Zero is refused on both protocols, a sub-millisecond value rounds up to
  1 ms, and anything past what the core can take is refused.
- **Symmetric connections.** Every connection type has the same method names where the protocols overlap, and every
  one has `close(self)`. No shared trait.
- **`Poll`.** It becomes a cheap `Clone` handle, still `!Send`. Subscriptions, listeners and servers each hold their
  own copy and lose their lifetime parameter.
- **`q::encode`** takes the message type.
- **Time.** `run_for` takes a `Duration`, under the same conversion rule as the connect timeout. Dead functions go.
- **Clock.** It becomes crate-private.

## User Stories

1. As a user, I want each type to have one path, `rayforce::ipc::Connection` or `rayforce::q::Connection`, so that
   docs, examples and my imports agree.
2. As a user reading code, I want the module to say which protocol a `Connection` speaks, so that `ipc::Connection`
   and `q::Connection` can't be confused.
3. As a user, I want to connect with `ipc::Connection::connect(rt, host, port, &ConnectOptions::default())` and the
   same shape for q, so that one call covers both protocols and all options.
4. As a user, I want to give credentials with `.credentials(user, password)` and leave them out otherwise, so that
   "no credentials" is not an empty string.
5. As a user connecting to a native IPC server that requires authentication, I want the core's authentication error
   when I pass no credentials, so that the cause is reported. (q reports a single code for both a failed handshake and
   failed authentication, which [S05](05-error-type.md) (Error type) maps to `Access`, so q can't tell the two apart.)
6. As a user, I want to set a connect timeout as a `Duration` on both protocols, so that I'm not tied to the core's
   default.
7. As a user, I want a zero timeout to be refused with a `Range` error on both protocols, so that the two protocols'
   opposite readings of zero (native "5 s default", q "block") can't surprise me.
8. As a user, I want the docs to say what the timeout bounds on each protocol, so that I know q's timeout also bounds
   every request on that connection while the native one bounds only the connect.
9. As a user of q subscriptions, I want to set keepalive in the same options, so that a dead **q peer** is noticed.
10. As a user who sets keepalive on a native IPC connection, I want `connect` to fail with an error saying the crate
    doesn't support it there, so that the setting isn't silently ignored.
11. As an operator, I want `{:?}` on connection options to show the user and hide the password, so that logs don't
    leak secrets.
12. As a library author, I want new connection options to be addable without breaking me, so that the options type
    has private fields and builder methods.
13. As a user, I want a warning when I call an options builder method or build a server and drop the result, so that
    a setting I thought I applied isn't lost.
14. As a user, I want `send`, `execute` and `close` to mean the same thing on every connection type, so that switching
    protocol changes the import, not the calls.
15. As a user, I want `close(self)` on a q `Connection`, so that I can end a connection explicitly as I can on the
    others.
16. As a user, I want dropping any connection to close it, so that forgetting `close` doesn't leak a socket.
17. As a user, I want a connection whose peer went away to fail its next use with `Io`, on both protocols, so that a
    dead connection is reported the same way everywhere.
18. As a user, I want fire-and-forget sends on the native connection to keep the core's name `send_async`, so that it
    matches the core's API.
19. As a user, I want `Poll` to be cheap to clone, so that a struct can hold the **Event loop** and a `Subscription`
    side by side.
20. As a user, I want to keep a `Subscription` in a `thread_local!` without `Box::leak`, so that a long-lived feed
    needs no unsafe-looking workaround.
21. As a user, I want `Poll`, every connection type and `Subscription` to be `!Send`, so that the compiler stops me
    using them off the **Scope thread**.
22. As a user, I want `poll.run_for(Duration::from_millis(200))`, so that the unit is in the type.
23. As a user building raw q frames, I want `q::encode(&msg, MsgType::Async)`, so that I never patch frame bytes by
    hand.
24. As a user serving native IPC, I want the server builder and server to carry no lifetime, so that I can store a
    running server in my own struct.
25. As a user of the request log, I want `RequestEnd`, `Ended` and `By` to be marked as types that may grow, so that a
    new outcome in a later release doesn't break my build.
26. As a user, I want `Keepalive` to be marked the same way, so that a new keepalive mode isn't a breaking change.
27. As a user, I want `Ended` and `By` to implement `Hash`, so that I can count outcomes in a map.
28. As a user, I want `set_restricted(bool)` to keep the core's shape, so that it reads like the core's
    `ray_poll_set_restricted`.
29. As a maintainer, I want the injectable clock to be crate-private, so that removing the request-budget watcher
    later is not a breaking change.
30. As a user, I want functions with no use outside the crate (`Poll::exit`, `q::Listener::selector_id`, the
    millisecond `connect_with`) removed, so that the API shows only what works.

## Implementation Decisions

- **Module layout.** `pub mod ipc` and `pub mod q`. The crate root re-exports neither module's types.
  - `ipc` holds `Connection` (today's `TcpClient`), `ServerBuilder` (today's `ServeIpc`), `Server` (today's
    `IpcServer`), `RequestEnd`, `Ended` and `By`.
  - `q` holds `Connection` (today's `QConnection`), `Listener` (today's `QListener`), `Subscription`, `Keepalive`,
    `MsgType`, `encode`, `decode_response` and `decode_response_cols`.
- **Server names.** Inside `ipc`, `IpcServer` becomes `Server` and `ServeIpc` becomes `ServerBuilder`, by the same
  rule that turns `q::QListener` into `q::Listener`: a type doesn't repeat its module's name.
- **Kept names.** `send_async` (the core's `ray_ipc_send_async`), `By`, `Ended` and `RequestEnd` keep their names.
  `set_restricted(bool)` keeps its `bool`, as the core's `ray_poll_set_restricted` takes one.
- **ConnectOptions.** One type at the crate root, used by both modules (inferred; it holds a `q::Keepalive`, so the
  root type names a q type).
  - Fields are private. `Default` means no credentials, the protocol's default timeout and `Keepalive::Auto`.
  - Builder methods take and return `self` and are `#[must_use]`: `credentials(user, password)` takes both as
    `impl Into<String>`, `timeout(Duration)`, `keepalive(Keepalive)`.
  - `Debug` prints the user and `<redacted>` for the password.

  Decision shape:

  ```rust
  impl ipc::Connection { pub fn connect(rt: &Runtime, host: &str, port: u16, opts: &ConnectOptions) -> Result<Self>; }
  impl q::Connection   { pub fn connect(rt: &Runtime, host: &str, port: u16, opts: &ConnectOptions) -> Result<Self>; }
  ```

  Host and port stay separate arguments, as the core takes them. The core resolves the host itself and may use the
  name. Every other connect entry point is removed.
- **Timeout conversion.** One rule for the connect timeout and for `run_for`.
  - `Duration::ZERO` fails with `Range` on both protocols. Neither core reading of zero is offered.
  - A value under 1 ms rounds up to 1 ms.
  - A value past `i32::MAX` milliseconds fails with `Range`.
  - With no timeout set, the native connection uses the core's 5 s default and q has none.
  - The docs state the scope on each protocol: the native timeout bounds the connect, while q's bounds the connect
    and every request on that connection.
- **Keepalive on native IPC.** The core's public header has no keepalive setting for its own IPC client. Its internal
  connect-with-options function is deliberately not bound, since the crate binds the public API. `ipc::Connection`
  `connect` fails when the options carry any keepalive other than `Auto` (inferred), with a message naming the reason
  and the code [S05](05-error-type.md) (Error type) assigns.
- **Symmetry.**
  - Where the protocols overlap, the methods have the same names and signatures: `send`, `execute(&self, &str) ->
    Result<Value>` and `close(self)`. `send` takes its message through the argument conversions [S07](07-value-kinds-and-conversions.md) (Value kinds and
    conversions) defines, `impl TryInto<Value, Error: Into<Error>>`, so a typed handle, an element newtype, an `i64`,
    `f64` or `bool`, their collections and `sym`/`string` text are accepted.
  - `q::Connection` gains `send` (inferred) and `close`. Its `send` encodes the **Value** as a sync q frame, as
    `Subscription` already does.
  - The native `Connection` keeps its per-call `send_timeout` and `execute_timeout`. The q protocol bounds a request
    by the connection's timeout, so those have no q twin.
  - `close` returns `()` on all three. `ray_ipc_close` returns nothing. `q_close` returns -1 for a bad descriptor or a
    failed `close(2)`, but `close(self)` consumes the handle either way and the caller has nothing to do with the
    failure, so the crate ignores it. Drop closes.
  - There is no shared `Connection` trait. Adding one later is not a breaking change.
- **Errors.** Which `ErrorCode` a failed connect, send or closed connection reports is defined by [S05](05-error-type.md) (Error type).
  This spec relies on it and changes no codes itself.
- **Poll.**
  - `Poll: Clone`, `!Send`, `!Sync`. A clone is a second handle to the same **Event loop**. Every method checks the
    thread's loop state, which has no destructor, so a clone used after teardown closed the loop fails cleanly.
  - [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points) replaces `Poll::install()` with `rt.poll()`. This spec relies on it.
  - `Subscription`, `q::Listener`, `ipc::ServerBuilder` and `ipc::Server` each hold a `Poll` by value, and carry no
    lifetime parameter. `q::Connection::attach` takes `&Poll` and clones it.
- **run_for.** `run_for(&self, Duration) -> Result<()>`. The negative "block forever" mode, the returned exit code and
  `Poll::exit` are removed.
- **q::encode.** `encode(msg: &Value, kind: MsgType) -> Result<Vec<u8>>`, with `MsgType { Async, Sync, Response }`,
  the q wire's three message kinds. [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points) gives `decode_response` and
  `decode_response_cols` their **Runtime token**.
- **Non-exhaustive types and Hash.** `RequestEnd`, `Ended`, `By` and `Keepalive` are `#[non_exhaustive]`. `Ended` and
  `By` implement `Hash`. `RequestEnd` keeps public fields for reading, so users can no longer construct it, which they
  had no reason to.
- **Clock.** `Clock` and `Monotonic` become crate-private, and `ServerBuilder::clock` is removed. The one integration
  test that injects a fake clock moves into the server module's unit tests. When the core enforces a per-request
  limit itself, the watcher and the clock are deleted, with no public change.
- **Debug formats.** [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table) gives every public type a `Debug`.
  This spec fixes the formats for its types. `Poll`, both `Connection`s, `Subscription`, `q::Listener`,
  `ipc::ServerBuilder` and `ipc::Server` show the host and port or the port, and whether the connection or loop is
  open. Never a pointer, never a credential.
- **Native handler arguments** are not here. [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points) changes the handler signature, the
  **Runtime token** and the `&[Value]` arguments together.

## Delivery

Two PRs, in order.
- **S11a.** The `ipc` and `q` modules and renames, `ConnectOptions` and the single `connect`, the timeout conversion,
  `send`, `execute` and `close` symmetry, `q::encode` with `MsgType`.
- **S11b.** `Poll: Clone` and the lifetime-free handles, `run_for(Duration)`, the dead functions removed, the
  crate-private `Clock`, `#[non_exhaustive]` and `Hash` on the serve types, the `Debug` formats.

## Testing Decisions

- A good test uses the public API against real sockets, as the current IPC and q tests do. It never reads private
  state.
- **Connect.** Native IPC and q connections with `ConnectOptions::default()`, with credentials, and with a short
  timeout against an address that does not answer. The timeout fails within its bound.
- **Timeout conversion.** `Duration::ZERO` fails with `Range` on both protocols. A value past `i32::MAX` milliseconds
  fails with `Range`. `run_for(Duration::ZERO)` fails the same way.
- **Authentication, native only.** Connecting without credentials to a native IPC server that requires them reports
  the core's authentication error, with the code from [S05](05-error-type.md) (Error type). On q, a refused login reports the single
  handshake code, mapped to `Access`.
- **Keepalive.** Keepalive other than `Auto` on a native IPC connection fails with the named reason. On q it is
  accepted.
- **Redaction.** The `Debug` output of options with credentials contains the user and not the password.
- **Symmetry.** `send`, `execute` and `close` round-trip on both connection types and on `Subscription`. A connection
  whose peer closed fails its next use with `Io`, on both protocols.
- **Lifetime-free handles.** A lifecycle test keeps a `Subscription` in a `thread_local!` with no `Box::leak`, and a
  struct holding a `Poll` and a `Subscription` compiles and runs.
- **encode.** Encoding with each `MsgType` sets the q header's message-type byte to 0, 1 or 2. An async frame sent
  through the existing q test server is accepted without a reply.
- **run_for.** A `Duration` slice returns after about that long when idle.
- **compile_fail doctests**, each with a passing twin:
  - sending a `Poll`, a `Connection` or a `Subscription` to another thread;
  - building `ConnectOptions` with a struct literal;
  - matching `Ended` without a wildcard arm from outside the crate;
  - with `#![deny(unused_must_use)]`, dropping the result of a `ConnectOptions` builder method.
- **Prior art.** The IPC, IPC-serve, q, q-serve, q-subscribe and lifecycle integration tests and their shared test
  support are ported to the new paths and names, not duplicated.

## Out of Scope

- Moving to the core releases that add a per-request limit (#89).
- `ToSocketAddrs` for the host and port. The core resolves the host itself.
- A shared trait over the two `Connection` types.
- A stream or iterator shape for `Subscription`. Pushes still reach a bound **Native handler**, because the core's
  function pointer carries no user data.
- Serving on port 0. The core's listen calls don't support it.
- Changing which error codes connection failures report. Owned by [S05](05-error-type.md) (Error type).
- `rt.poll()`, the **Runtime token** on `decode_response`, and the **Native handler** signature. Owned by [S06](06-runtime-bound-entry-points.md)
  (Runtime-bound entry points).

## Further Notes

- Depends on:
  - [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), so the IPC docs page compiles and shows what this
    spec breaks;
  - [S05](05-error-type.md) (Error type), for error codes and the error type;
  - [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points), for `rt.poll()` and the **Runtime token** on `connect`;
  - [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), for the argument conversions `send` uses;
  - [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time), because the q and IPC tests read vectors through its new reads and are
    ported after it.
- Blocks: [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release).
- Run [S10](10-lambda.md) (Lambda) after this spec, not beside it. Both touch the runtime module, the lifecycle tests and the crate
  root.
- The IPC docs page and the README's connection examples change shape. [S04](04-groundwork-doctests-lints.md) makes them fail until they are updated
  here.
