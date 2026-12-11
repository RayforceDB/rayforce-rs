//! Rust bindings for RayforceDB v2: its columnar engine and its Rayfall
//! language, run in your process.
//!
//! The crate links the core and calls its C API (`ray_*`) directly, through
//! [`rayforce_sys`], which code that needs the raw bindings depends on by
//! name; this crate re-exports none.
//!
//! ```
//! use rayforce::Runtime;
//!
//! let two = Runtime::scope(|rt| Ok(rt.eval("(+ 1 1)")?.to_string()))?;
//! assert_eq!(two, "2");
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # The runtime and its scope thread
//!
//! The core allows one live runtime per process, and keeps its VM and heap
//! in one thread's thread-locals. [`Runtime::scope`] is the only way to get
//! one. It starts a thread, creates the runtime there, runs your closure on
//! that thread with a `&Runtime`, and tears the runtime down before it
//! returns, on the error path and on unwind alike.
//!
//! So the closure runs on another thread than the one that called `scope`. It
//! does not see the caller's thread-locals, and a reentrant lock the caller
//! holds, such as `io::stdout().lock()`, hangs it once the closure takes the
//! same lock. Scopes run one after another, never nested and never two at
//! once, and a second one returns an error.
//!
//! Everything the engine backs is `!Send` and `!Sync`: a [`Value`] of any
//! kind, a connection, a handle on the event loop. `scope` requires `Send` of
//! the closure and of its result, so none of them leaves the scope, which
//! matters because the core unmaps its heap when the runtime ends, whatever
//! the reference counts say. Return plain Rust data instead.
//! [`Runtime::scope`] has the details, under *What the thread changes* and
//! *Teardown*, and how a borrow of the engine's memory stays inside its
//! closure, [#113] fixed, under *Borrows of the engine's memory*.
//!
//! # The runtime token
//!
//! An engine call that holds no handle takes the `&Runtime` the closure
//! receives, as a method on [`Runtime`] or as an `rt` argument: evaluating,
//! reading and setting globals, binding a handler ([`env`](mod@env)), the
//! event loop, connecting ([`ipc`], [`q`]), decoding bytes
//! ([`Value::deserialize`]), loading a table from files ([`io`]) and
//! running an [`Expr`]. A `&Runtime` cannot reach another thread, so such a
//! call from a thread you spawn inside the scope does not compile.
//!
//! A value constructor, such as `Value::try_from(42)`, takes no token. Called
//! on a thread with no live runtime, it panics, by
//! [the panic rule](Runtime#the-panic-rule), and each function that can panic
//! that way says so in a `# Panics` section.
//!
//! # Values and kinds
//!
//! A [`Value`] is a handle to one engine object: an atom, a vector, a list, a
//! dict, a table or a lambda. Cloning it bumps the core's reference count and
//! copies nothing. The handle names its kind in its type:
//! [`Value<Table>`](types::Table), [`Value<Vector<I64>>`](types::Vector),
//! [`Value<List>`](types::List), [`Value<Dict>`](types::Dict),
//! [`Value<Lambda>`](types::Lambda), and plain `Value`, which is
//! [`Value<Any>`](types::Any), when the kind is not known, as for an `eval`
//! result or an IPC reply. Every handle is the same one pointer. A method lives
//! on the kind it applies to, so a table method called on a dict does not
//! compile.
//!
//! `try_into` narrows a `Value` to a kind, checking the engine's type once,
//! and fails with [`ErrorCode::Type`], naming what it found.
//! [`downcast_ref`](Value::downcast_ref) tries a kind on a borrow, and
//! [`into_any`](Value::into_any) widens back. [`Value::ty`] answers the
//! engine's [`Type`], which prints as the core's `type` builtin names it.
//!
//! ```
//! use rayforce::types::Table;
//! use rayforce::{Runtime, Value};
//!
//! let rows = Runtime::scope(|rt| {
//!     let t: Value<Table> = rt.eval("(table [a b] (list [1 2 3] [4.0 5.0 6.0]))")?.try_into()?;
//!     assert!(rt.eval("42")?.downcast_ref::<Table>().is_none());
//!     Ok(t.len())
//! })?;
//! assert_eq!(rows, 3);
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Conversions
//!
//! Rust data goes in and comes out through `From` and `TryFrom`.
//! `Value::try_from(42)` builds an `i64` atom, and `i64::try_from(&v)` reads
//! one back. `Value::<Vector<F64>>::try_from([1.5, 2.5])` builds a vector
//! from an array, a `Vec` or a slice. A function that takes any value, such
//! as [`Runtime::set_global`], takes anything that converts into one: a
//! handle of any kind, an `i64`, an `f64`, a `bool`, or a `Vec`, array or
//! slice of them. Those three are the only native types that convert; an
//! `i32` goes through its element type, `Value::from(I32::try_from(x)?)`, and
//! text through [`sym`] or [`string`]. [`Value`] lists every conversion.
//!
//! # Nulls and the element types
//!
//! The core keeps a null in-band, as a value each type reserves: `i64::MIN`
//! is the `i64` null, NaN the `f64` one, and 16 zero bytes the GUID one. The
//! element types, [`I64`], [`F64`], [`Date`], [`Guid`] and the rest, are the
//! core's values, null included, laid out as the core stores them, so
//! [`with_slice`](Value::with_slice) lends a closure a vector's storage as
//! `&[I64]` with no copy.
//!
//! `get()` is the only way out to Rust, and answers `None` for the null.
//! `TryFrom` is the only way in, and refuses the reserved value with
//! [`ErrorCode::Range`], so a number meant as data is never stored as a
//! missing one. `NULL` writes the null: a column with missing values is
//! built from the element types. [`Value::null`] is the untyped null, the
//! engine's `null`, and [`Value::is_null`] is true for it and for a null
//! atom of any type.
//!
//! ```
//! use rayforce::types::{Vector, I64};
//! use rayforce::{ErrorCode, Runtime, Value};
//!
//! assert_eq!(I64::try_from(i64::MIN).unwrap_err().code(), ErrorCode::Range);
//! let read = Runtime::scope(|_rt| {
//!     let v = Value::<Vector<I64>>::from([I64::try_from(7)?, I64::NULL]);
//!     Ok(v.iter().map(I64::get).collect::<Vec<_>>())
//! })?;
//! assert_eq!(read, [Some(7), None]);
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Text
//!
//! The core has two text types. A **symbol** is interned, stored as an id
//! and compared as one, for names and categories. A **string** is bytes,
//! UTF-8 or not. The writer says which: [`sym`]`("AAPL")` is a symbol and
//! [`string`]`("AAPL")` a string, and no bare `&str` converts into a value.
//!
//! A read copies the exact bytes out as a [`TextBuf`], or lends them to a
//! closure as [`&Text`](text::Text), and leaves the decoding to you:
//! [`Text::as_str`] refuses bytes that are not UTF-8, and [`Text::as_bytes`]
//! gives them as they are; [`TextBuf::into_string`] gives a `String`. The empty text is the core's
//! null for both types, so writing `sym("")` fails; [`Sym::NULL`] and
//! [`Str::NULL`] write it.
//!
//! ```
//! use rayforce::text::sym;
//! use rayforce::types::{Sym, Vector};
//! use rayforce::{Runtime, Value};
//!
//! let first = Runtime::scope(|_rt| {
//!     let v = Value::<Vector<Sym>>::try_from([sym("AAPL"), sym("MSFT")])?;
//!     Ok(v.get(0)?.flatten().expect("element 0 is a symbol"))
//! })?;
//! assert_eq!(first, "AAPL");
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Time
//!
//! [`Date`], [`Time`], [`Timestamp`] and [`Timespan`] are element types like
//! the numbers, null included. Each holds the core's count: days since
//! 2000-01-01, milliseconds since midnight, nanoseconds since 2000-01-01
//! 00:00 UTC, and nanoseconds. With no feature, a [`Timestamp`] converts to
//! and from std's `SystemTime`, and a [`Timespan`] to and from its
//! `Duration`, refusing a value the other side cannot hold, such as a
//! negative span. With the opt-in `jiff` feature, each converts to and from
//! jiff's `civil::Date`, `civil::Time`, `Timestamp` and `SignedDuration`;
//! with `chrono`, to and from chrono's. A time keeps whole milliseconds.
//!
//! ```
//! use rayforce::types::Timestamp;
//! use std::time::{Duration, SystemTime, UNIX_EPOCH};
//!
//! // 2000-01-01 00:00:01 UTC, a second past the core's epoch.
//! let at = UNIX_EPOCH + Duration::from_secs(946_684_801);
//! let ts = Timestamp::try_from(at)?;
//! assert_eq!(ts.get(), Some(1_000_000_000));
//! assert_eq!(Option::<SystemTime>::try_from(ts)?, Some(at));
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Errors
//!
//! Every fallible function returns a [`Result`], whose error is [`Error`],
//! shaped like `std::io::Error`. Match on [`Error::code`], an [`ErrorCode`]:
//! for an error the engine raised, the core's own category, such as `type`
//! or `name`; for one the bindings raise, the category that names the
//! failure. Each function lists the codes it returns under `# Errors`. The
//! text, from `Display`, is one line, `code: message`, and is meant for
//! people. [`Error::other`] wraps an error of your own, so it leaves the
//! closure with `?` and keeps its cause, and [`Error::get_ref`] gives the
//! wrapped error back to downcast.
//!
//! ```
//! use rayforce::{ErrorCode, Runtime};
//!
//! let missing = Runtime::scope(|rt| match rt.eval("(+ price 1)") {
//!     Ok(_) => Ok(false),
//!     Err(e) if e.code() == ErrorCode::Name => Ok(true),
//!     Err(e) => Err(e),
//! })?;
//! assert!(missing);
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Expressions
//!
//! A query is plain Rust data. [`col`] names a column, a Rust value or
//! [`lit`] makes a literal, and operators and methods combine them into an
//! [`Expr`]. Building one needs no runtime and touches no engine, so you can
//! build a query at start-up or in a test and move it into the scope.
//! [`select`](Value::select) and [`update`](Value::update) on a table take
//! expressions, and `execute` lowers the tree to Rayfall and runs it. `{:?}`
//! prints the Rayfall it runs. A symbol literal is a value:
//! `col("sym").eq(sym("AAPL"))` compares with the text, never with a column
//! or global named `AAPL`. [`expr`] covers names, literals and the
//! aggregates.
//!
//! ```
//! use rayforce::expr::col;
//! use rayforce::text::sym;
//! use rayforce::types::Table;
//! use rayforce::{Runtime, Value};
//!
//! let big_aapl = col("sym").eq(sym("AAPL")).and(col("size").gt(100));
//! let rows = Runtime::scope(move |rt| {
//!     let t: Value<Table> = rt
//!         .eval("(table [sym size] (list ['AAPL 'AAPL 'MSFT] [50 150 200]))")?
//!         .try_into()?;
//!     Ok(t.select().filter(big_aapl).execute()?.len())
//! })?;
//! assert_eq!(rows, 1);
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # Lambdas
//!
//! A function written in Rayfall is a [`Value<Lambda>`](types::Lambda). It
//! comes from evaluation, and `try_into` narrows it, as it does every kind.
//! [`call`](Value::call) runs it with plain Rust arguments: a tuple, an
//! array, a `Vec` or a slice. [`apply`](Value::apply) builds an [`Expr`]
//! that runs it inside a query. To have the engine call Rust instead, bind a
//! handler with [`env`](mod@env).
//!
//! ```
//! use rayforce::types::Lambda;
//! use rayforce::{Runtime, Value};
//!
//! let sum = Runtime::scope(|rt| {
//!     let add: Value<Lambda> = rt.eval("(fn [x y] (+ x y))")?.try_into()?;
//!     Ok(i64::try_from(&add.call((10, 32))?)?)
//! })?;
//! assert_eq!(sum, 42);
//! # Ok::<(), rayforce::Error>(())
//! ```
//!
//! # IPC and q
//!
//! [`ipc`] speaks RayforceDB's own wire: [`ipc::Connection`] sends queries
//! and values to a server, and `poll.ipc().serve(addr, &opts)`
//! ([`ipc::Wire::serve`]) serves the runtime's engine to clients, with an
//! optional time budget per request. [`q`] speaks the q wire, to kdb+ and
//! other q peers: [`q::Connection`] for requests, [`q::Subscription`] for a
//! tickerplant's pushes, and `poll.q().serve(addr, &opts)`
//! ([`q::Wire::serve`]) to listen. A connection takes the runtime token and a
//! `ConnectOptions` of its wire's own, [`ipc::ConnectOptions`] or
//! [`q::ConnectOptions`]. Pushes and served requests arrive on the runtime's
//! event loop, a [`Poll`] from [`Runtime::poll`], which you run for a slice
//! at a time.
//!
//! A server on either wire listens on the address it is given, and
//! `0.0.0.0` is every interface, so anyone who reaches its port can run
//! code in the runtime. Read *Serving* on the
//! [`ipc`] page before you serve.
//!
//! # Features
//!
//! No feature is on by default; std's `SystemTime` and `Duration` convert
//! with none, as *Time* above shows. Each feature below is one you opt
//! into: the first two are time libraries, the third serde.
//!
//! - `jiff`: the time types convert to and from jiff's `civil::Date`,
//!   `civil::Time`, `Timestamp` and `SignedDuration`. jiff builds without
//!   its time zone database. Turn it on with `features = ["jiff"]`.
//! - `chrono`: the same conversions for chrono's `NaiveDate`, `NaiveTime`,
//!   `DateTime<Utc>` and `Duration`. Turn it on with
//!   `features = ["chrono"]`.
//! - `serde`: `rayforce::serde::from_table` reads a table's rows into your
//!   own types that derive `Deserialize`. Turn it on with
//!   `features = ["serde"]`.
//!
//! Each builds alone, and all build together. Without `jiff` or `chrono`,
//! the time types still read and write the core's counts. On docs.rs,
//! rustdoc marks each item a feature adds with that feature.
//!
//! # Where to go next
//!
//! - [`Value`], for every conversion to and from Rust, and the methods of
//!   each kind.
//! - [`types`], for the kinds, the element types and [`Type`], and
//!   [`text`], for writing and reading text.
//! - [`expr`], for names, literals and the aggregates of a query, and
//!   [`Select`] and [`Update`] for the builders.
//! - [`io`], for the formats a table is kept on disk in: CSV, splayed and
//!   parted.
//! - `rayforce::serde`, with the `serde` feature, to read a table's rows
//!   into your own types.
//! - [`env`](mod@env), to bind Rust functions the engine calls.
//! - [`ipc`] and [`q`], for each protocol's lifecycle and event loop.
//! - The guide at <https://rs.rayforcedb.com>, which walks through tables
//!   and queries.
//! - [Migrating from 1.x], in the changelog, which maps each 1.x call to
//!   its 2.0 form.
//!
//! [`Type`]: types::Type
//! [`I64`]: types::I64
//! [`F64`]: types::F64
//! [`Date`]: types::Date
//! [`Guid`]: types::Guid
//! [`Time`]: types::Time
//! [`Timestamp`]: types::Timestamp
//! [`Timespan`]: types::Timespan
//! [`Sym::NULL`]: types::Sym::NULL
//! [`Str::NULL`]: types::Str::NULL
//! [`sym`]: text::sym
//! [`string`]: text::string
//! [`Text`]: text::Text
//! [`Text::as_str`]: text::Text::as_str
//! [`Text::as_bytes`]: text::Text::as_bytes
//! [`TextBuf`]: text::TextBuf
//! [`TextBuf::into_string`]: text::TextBuf::into_string
//! [`col`]: expr::col
//! [`lit`]: expr::lit
//! [`Expr`]: expr::Expr
//! [`Select`]: expr::Select
//! [`Update`]: expr::Update
//! [#113]: https://github.com/RayforceDB/rayforce-rs/issues/113
//! [Migrating from 1.x]: https://rs.rayforcedb.com/content/CHANGELOG.html#migrating-from-1x
#![cfg_attr(docsrs, feature(doc_cfg))]

// A unit test that needs a crate-private seam (the serve watcher's clock)
// drives a real server through the integration tests' support, which names
// the crate `rayforce`.
#[cfg(test)]
extern crate self as rayforce;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

/// Compiles only for `Send + Sync` types. A plain-data type the docs let
/// cross a [`Runtime::scope`] asserts it beside its definition, so a field
/// that takes either away fails the build there.
macro_rules! assert_send_sync {
    ($($t:ty),+ $(,)?) => {
        const _: () = {
            const fn send_sync<T: Send + Sync>() {}
            $(send_sync::<$t>();)+
        };
    };
}

mod connect;
#[cfg(doctest)]
mod docs_site;
pub mod env;
mod error;
pub mod expr;
pub mod io;
pub mod ipc;
mod macros;
mod poll;
pub mod q;
mod raw;
mod runtime;
#[cfg(feature = "serde")]
#[cfg_attr(docsrs, doc(cfg(feature = "serde")))]
pub mod serde;
pub mod text;
pub mod types;
mod value;

pub use error::{Error, ErrorCode, Result};
pub use poll::Poll;
pub use runtime::Runtime;
pub use value::Value;
