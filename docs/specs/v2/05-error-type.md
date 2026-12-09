# feat(error)!: one opaque Error, shaped like std::io::Error

## Problem Statement

`RayError` has three public fields: the code, a code string and a message. The code string repeats the code, and an
empty string doubles as a marker for "raised by the bindings". Because the fields are public, the crate cannot add a
cause or change how it stores a message without breaking every caller.

The error has no `source()`. When a name holds an interior NUL byte, or a thread fails to start, the cause is
flattened into the message text, so a caller who logs the error chain loses it.

Errors the bindings raise themselves almost all carry `ErrorCode::Other`. Asking for the wrong element type, or an
index past the end, gives `Other` where the core would give `Type` or `Range`. A caller cannot tell those apart
without reading the message.

Connecting is worse. The core reports twelve distinct connect failures for Rayforce IPC (refused, password needed,
credentials rejected, wire version, timeout, socket error, transport policy, and more), and rayforce-q reports three
for q. The bindings turn every one of them into `Other`, so the client tests match on message text to tell them
apart.

A caller also has no way to send their own error out of a `Runtime::scope` closure with its cause intact. And a
failed type check allocates two strings even when the caller only tries one type and moves on to the next.

## Solution

One opaque `rayforce::Error`, built the way `std::io::Error` is:

- the fields are private;
- `code()` returns the `ErrorCode`, which stays `#[non_exhaustive]` and keeps the core's names;
- `source()` returns the underlying cause when there is one;
- `Error::other(e)` wraps any error type, so a caller's own error leaves a scope with its cause intact.

The text lives in `Display`, in one fixed format: the code string, a colon, then the message. `ErrorCode` gets
`as_str()`, returning the core's code string, and its own `Display`.
Errors the bindings raise carry the core code that names the failure. Every connect failure maps to a code a caller
can match. A type mismatch stores what was expected and what was found, and builds its message only when printed.

`Error` stops being `Clone` and `PartialEq`, as `std::io::Error` is neither.

## User Stories

1. As a caller, I want to match on `err.code()`, so that I can handle a refused connection apart from a rejected password without reading message text.
2. As a caller, I want `ErrorCode` to stay `#[non_exhaustive]`, so that a code the core adds later does not break my `match`.
3. As a caller, I want `err.code().as_str()` to return the core's code string, so that my logs show the same word the core's own logs show.
4. As a caller, I want `Display` on an error to read as one line in a fixed format, `<code>: <message>`, so that I can log it as it is and a test can match on its start.
5. As a caller, I want `source()` to return the cause, so that an error reporter that walks the chain shows the NUL byte or the OS error underneath.
6. As a caller writing a scope closure, I want `Error::other(my_error)`, so that my own error type leaves the scope with its cause intact.
7. As a caller, I want `Error::new(code, cause)` to accept a message or any error, as `io::Error::new` does, so that a native handler or helper of mine can raise an error with a code of my choosing.
8. As a caller asking for the wrong kind of value, I want the error to carry `Type`, so that I can tell a type mismatch apart from any other failure.
9. As a caller reading past the end of a vector, I want the error to carry `Range`, so that an index error reads as one.
10. As a caller trying several kinds in turn, I want a failed type check not to allocate, so that trying the next kind costs a comparison and not two strings.
11. As a caller connecting with Rayforce IPC, I want a refused connection, a timeout, a socket error, a failed handshake, a transport policy refusal and a failed upgrade to carry `Io`, so that "the network failed" is one arm.
12. As a caller connecting with Rayforce IPC, I want a missing password and rejected credentials to carry `Access`, so that "the server would not let me in" is one arm.
13. As a caller connecting with Rayforce IPC, I want a wire version mismatch to carry `Version`, so that I can tell an incompatible server apart from a broken network.
14. As a caller, I want the core running out of resources during connect to carry `Limit`, so that I can back off and retry.
15. As a caller connecting to a q peer, I want a socket failure and a timeout to carry `Io`, and a failed handshake to carry `Access`, so that both protocols answer with the same codes.
16. As a caller, I want a socket error to expose the OS error through `source()` where the core or rayforce-q reports an errno, so that I see the errno it saw.
17. As a caller, I want a closed event loop to keep refusing with `Other` and a message naming the refusing call, so that the behaviour from #78 and #86 stays as documented.
18. As a test author, I want every client test to assert on a code, so that a reworded message does not break a test.
19. As a maintainer, I want the error type's fields private, so that adding a cause or changing how a message is stored is not a breaking change.
20. As a reader of the API, I want `Result<T>` to default its error to `rayforce::Error` while accepting another, so that `Result<T, MyError>` works in my code that imports the alias.
21. As a caller, I want `Error` to be `Send` and `Sync`, so that an error can leave a scope's thread and travel inside my own error types.
22. As a caller whose scope failed to start its thread, I want the OS error as `source()`, so that I see why.

## Implementation Decisions

- The public shape (decision):

  ```rust
  pub struct Error { /* private */ }

  impl Error {
      pub fn new<E>(code: ErrorCode, error: E) -> Self
      where E: Into<Box<dyn std::error::Error + Send + Sync>>;   // as io::Error::new: a &str, a String or an error
      pub fn other<E>(error: E) -> Self
      where E: Into<Box<dyn std::error::Error + Send + Sync>>;   // as io::Error::other
      pub fn code(&self) -> ErrorCode;
  }
  // Error: Send + Sync, asserted at compile time
  impl std::error::Error for Error { /* source() */ }
  impl fmt::Display for Error { .. }
  impl fmt::Debug for Error { .. }

  impl ErrorCode {
      pub fn as_str(self) -> &'static str;   // the core's code string: "type", "io", "reserve", ...
  }
  // ErrorCode: Debug, Clone, Copy, PartialEq, Eq, Hash, Display

  pub type Result<T, E = Error> = std::result::Result<T, E>;
  ```

- The type is named `Error`, not `RayError`. Callers write `rayforce::Error`, the way they write `io::Error` and
  `fmt::Error`.
- There is no `message()` accessor. `Display` is the text, as with `std::io::Error`.
- `Display` prints `<code>: <message>`, where `<code>` is `ErrorCode::as_str()`. For `ErrorCode::Other` that string is
  `error`, the word the core itself returns past its last code. For an error built by `Error::new` or `Error::other`
  from another error, the message is that error's `Display`. Tests and logs can rely on this format.
- `Error::new` and `Error::other` follow `std::io::Error`: a `&str` or `String` becomes the message, and any other
  error becomes the `source()`. `Error::other` carries `ErrorCode::Other`.
- `Error` is `Send + Sync`, and a compile-time assertion keeps it so. `Runtime::scope` returns it across threads.
- Inside, the error is a small private enum: a core error (code plus the core's message), a type mismatch (the
  expected kind's name as a `&'static str`, plus the found type), a wrapped cause (code plus a boxed error), and a
  static message (code plus a `&'static str`). Only the core error and `Error::new` hold an owned `String`. A
  mismatch formats when displayed and allocates nothing when built.
- The found type in a mismatch is whatever the crate uses to name an engine type when this spec lands. [S07](07-value-kinds-and-conversions.md) (Value
  kinds and conversions) switches it to the public `Type` enum.
- Errors the bindings raise use the core code that names the failure:

  | Failure | Code |
  |---|---|
  | value of the wrong kind or element type | `Type` |
  | index or count out of bounds | `Range` |
  | text holding an interior NUL byte | `Domain`, with the `NulError` as `source()` |
  | a closed event loop refusing a call | `Other`, message names the call |
  | the scope's thread or the serve watcher thread failing to start | `Other`, with the OS error as `source()` |
  | anything else the bindings raise | `Other` |

- Rayforce IPC connect failures map from the core's codes:

  | Core result | Code |
  |---|---|
  | refused, timeout, socket, handshake cut short, transport policy, upgrade | `Io` |
  | password needed, credentials rejected | `Access` |
  | credentials too long (a length the client chose) | `Range` (inferred) |
  | wire version | `Version` |
  | resources | `Limit` |
  | no poll attached | `Other` (cannot happen once [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points) creates the poll) |

  A socket error carries the OS error, built from the core's errno, as its `source()`.
- q connect failures map from rayforce-q's codes: socket and timeout to `Io`, handshake to `Access`. rayforce-q has
  one code for a failed handshake and a rejected login, so both read as `Access`.
- q requests already fail with `Io` when the exchange fails, and with `Other` when encoding or decoding fails (#94).
  This spec keeps that split.
- `Runtime::scope` keeps returning `Result<R>` with the crate's error. Making its error type generic breaks type
  inference at most of the call sites that end in `Ok(())`.
- `Error` is not `Clone` and not `PartialEq`. The CHANGELOG says so, and points to `code()` for comparisons.

## Testing Decisions

- Tests assert on `code()` and on `source()`, and on message text only where the text itself is the behaviour (the
  closed-loop refusals naming their call).
- The client tests' message-text matches become code matches: refused, wrong password, no password, timeout and a q
  peer going away, each against the code in the tables above.
- A test walks `source()` for an interior NUL in a global's name and for an error wrapped with `Error::other`.
- A test prints a type mismatch and checks that both the expected and the found kind appear.
- A test in its own test binary installs a counting global allocator and checks that a failed type check allocates
  nothing. It counts allocations on the scope thread only, because the scope runs on its own thread and other threads
  allocate meanwhile. Prior art for a dedicated binary: the no-runtime test, which runs alone for a similar reason.
- A test checks the `Display` format for a core error, a binding error and an error built with `Error::other`.
- A compile-time assertion checks `Error: Send + Sync`.
- Prior art: the existing tests that assert on error codes for reserved names and failed writes, and the IPC and q
  client tests that cover refused, timed-out and closed connections.

## Out of Scope

- New `ErrorCode` variants beyond the core's codes and `Other`.
- `From` conversions into `Error` from other error types. `Error::other` covers them, and a `From` impl can be added
  later without a break.
- Moving the connect entry points onto the runtime token. [S11](11-ipc-and-q-connections.md) (IPC and q connections) reshapes them.

## Further Notes

- Depends on: [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table).
- Blocks: [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points), [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text,
  time), [S11](11-ipc-and-q-connections.md) (IPC and q connections), [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release). Each raises errors in this shape.
- The CHANGELOG entry, in the `**Breaking:**` form, lists the code changes callers will see: a refused or timed-out
  connect moves from `Other` to `Io`, and a rejected password from `Other` to `Access`. q execute's move to `Io`
  already shipped in #94.

### Delivery

One pull request. Seam: the integration tests that assert on `code()`, `source()` and `Display`, plus the allocator
test binary.
