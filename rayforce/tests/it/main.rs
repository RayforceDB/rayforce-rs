//! The integration tests, one binary with a module for each area of the
//! crate. A file beside this folder is a binary of its own, and says why.

#[path = "../support/mod.rs"]
mod support;

mod expr;
mod ipc;
mod q;
mod runtime;
mod text;
mod types;
