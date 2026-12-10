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
//! *Teardown*, and [#113] the one known hole, a leaked `Value`.
//!
//! # The runtime token
//!
//! An engine call that holds no handle takes the `&Runtime` the closure
//! receives, as a method on [`Runtime`] or as an `rt` argument: evaluating,
//! reading and setting globals, binding a handler ([`env`](mod@env)), the
//! event loop, connecting ([`ipc`], [`q`]), loading a table from files and
//! running an [`Expr`]. A `&Runtime` cannot reach another thread, so such a
//! call from a thread you spawn inside the scope does not compile.
//!
//! A value constructor, such as `Value::try_from(42)`, takes no token. Called
//! on a thread with no live runtime, it panics, by
//! [the panic rule](Runtime#the-panic-rule), and each function that can panic
//! that way says so in a `# Panics` section.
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
//! closure with `?` and keeps its cause.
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
//! # Where to go next
//!
//! - [`Value`], for the value kinds and the conversions to and from Rust.
//! - [`expr`], to build a query as plain data, and [`Lambda`], for functions
//!   written in Rayfall.
//! - [`env`](mod@env), to bind Rust functions the engine calls.
//! - [`ipc`] and [`q`], to talk to a server, or serve, over either protocol.
//! - The guide at <https://rs.rayforcedb.com>, which walks through tables
//!   and queries.
//!
//! [#113]: https://github.com/RayforceDB/rayforce-rs/issues/113
#![cfg_attr(docsrs, feature(doc_cfg))]
#![allow(
    missing_docs,
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::must_use_candidate,
    clippy::return_self_not_must_use,
    clippy::unused_self,
    clippy::wrong_self_convention,
    clippy::iter_without_into_iter,
    reason = "S12 (documentation audit and 2.0 release) writes the docs and settles \
              the public signatures these ask to change, then removes this allowance"
)]

// A unit test that needs a crate-private seam (the serve watcher's clock)
// drives a real server through the integration tests' support, which names
// the crate `rayforce`.
#[cfg(test)]
extern crate self as rayforce;
#[cfg(test)]
#[path = "../tests/support/mod.rs"]
mod test_support;

mod connect;
mod convert;
mod dict;
#[cfg(doctest)]
mod docs_site;
mod elem;
pub mod env;
mod error;
pub mod expr;
pub mod ipc;
mod kinds;
mod lambda;
mod list;
mod ops;
mod poll;
pub mod q;
mod query;
mod raw;
mod runtime;
mod scalars;
mod serve;
mod table;
mod text;
mod types;
mod value;
mod vector;

pub use connect::ConnectOptions;
pub use dict::DictIter;
pub use error::{Error, ErrorCode, Result};
pub use expr::{col, lit, Expr};
pub use kinds::{Any, Dict, Kind, Lambda, List, Table, Typed, Vector};
pub use lambda::IntoArgs;
pub use list::ListIter;
pub use ops::Operation;
pub use poll::Poll;
pub use query::{Order, Select, Update};
pub use runtime::Runtime;
pub use text::{string, sym, Str, StrText, Sym, SymText, Text, TextIter};
pub use types::{Elem, Type};
pub use value::Value;
pub use vector::{
    Date, FixedElem, Guid, Time, Timespan, Timestamp, VecElem, B8, F32, F64, I16, I32, I64, U8,
};
