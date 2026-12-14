//! The integration tests, one binary with a module for each area of the
//! crate. The files beside this folder are binaries of their own: a global
//! allocator every test in a binary would share (`extend_alloc`,
//! `mismatch_alloc`, `password_wipe`, `serde_alloc`), a process that never
//! made a runtime (`no_runtime`), the fuzz `make fuzz` runs by name
//! (`lifecycle_fuzz`), the run against a real q (`q_real`), and the docs
//! site's pages (`docs_site`).

#[path = "../support/mod.rs"]
mod support;

mod common;
mod expr;
mod io;
mod ipc;
mod q;
mod runtime;
mod serde;
mod text;
mod types;
