//! Convenient, high-performance Rust bindings for RayforceDB v2.
//!
//! Binds the core `ray_*` C API directly (via [`rayforce_sys`], which code that
//! needs the raw bindings depends on by name; this crate re-exports none). The crate is
//! single-threaded by construction: the core runs on one thread with a
//! thread-local VM and allows a single live [`Runtime`] per process.
//! [`Runtime::scope`] brackets it: the closure gets a `&Runtime` for as long as
//! it runs, and everything built inside is torn down with it.
//!
//! ```no_run
//! rayforce::Runtime::scope(|rt| {
//!     let two = rt.eval("(+ 1 1)")?;
//!     assert_eq!(two.to_string(), "2");
//!     Ok(())
//! })
//! # .unwrap();
//! ```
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
