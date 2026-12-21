//! The crate wipes its copies of a password before it frees them: the
//! options' own copy, a clone's, a replaced one, and the NUL-terminated copy
//! `connect` makes for the C call.
//!
//! Its own test binary on purpose: it installs a global allocator that looks
//! in every block it frees for the password, which every test in a binary
//! would share. The core's and rayforce-q's copies are C allocations it never
//! sees.

mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use rayforce::{ipc, q, ErrorCode, Runtime};
use support::{free_port, PASSWORD_WIPE_PORTS};

/// The password, in no other heap block: the test passes it as a `&'static
/// str`, so the only heap copies are the ones the crate makes.
const PASSWORD: &str = "pw-wipe-7f3c9a1e";

/// Freed blocks that still held [`PASSWORD`].
static FREED_WITH_PASSWORD: AtomicUsize = AtomicUsize::new(0);

struct Scanning;

impl Scanning {
    /// Count the block if it holds the password past its first byte, which
    /// `CString`'s own drop zeroes and nothing else. Allocates nothing.
    ///
    /// # Safety
    ///
    /// `ptr` is a live block of `layout`, readable for `layout.size()` bytes.
    unsafe fn scan(ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract: live and readable for that long.
        let block = unsafe { std::slice::from_raw_parts(ptr, layout.size()) };
        let tail = &PASSWORD.as_bytes()[1..];
        if block.windows(tail.len()).any(|w| w == tail) {
            FREED_WITH_PASSWORD.fetch_add(1, Ordering::SeqCst);
        }
    }
}

// SAFETY: forwards every call to `System` unchanged; the scan only reads a
// block the caller still owns, before it is freed or moved, and neither
// allocates nor panics.
unsafe impl GlobalAlloc for Scanning {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc`, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `dealloc`'s contract: `ptr` is a live block of `layout`.
        unsafe { Self::scan(ptr, layout) };
        // SAFETY: the caller's contract for `dealloc`, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's contract for `alloc_zeroed`, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // A move leaves the old block's bytes behind, as a free does.
        // SAFETY: `realloc`'s contract: `ptr` is a live block of `layout`.
        unsafe { Self::scan(ptr, layout) };
        // SAFETY: the caller's contract for `realloc`, passed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Scanning = Scanning;

/// How many blocks `f` freed with the password still in them.
fn freed_with_password(f: impl FnOnce()) -> usize {
    let before = FREED_WITH_PASSWORD.load(Ordering::SeqCst);
    f();
    FREED_WITH_PASSWORD.load(Ordering::SeqCst) - before
}

#[test]
fn the_options_their_clones_and_a_replaced_password_are_wiped() {
    let left = freed_with_password(|| {
        let opts = ipc::ConnectOptions::default().credentials("me", PASSWORD);
        let clone = opts.clone();
        // Replacing the credentials drops the old pair.
        let replaced = clone.credentials("me", "another");
        let shown = format!("{opts:?} {replaced:?}");
        assert!(
            shown.contains("<redacted>") && !shown.contains(PASSWORD),
            "{shown}"
        );
    });
    assert_eq!(left, 0, "freed blocks still holding the password");
}

#[test]
fn the_copy_connect_makes_for_the_c_call_is_wiped() {
    Runtime::scope(|rt| {
        let q_opts = q::ConnectOptions::default()
            .credentials("me", PASSWORD)
            .connect_timeout(Duration::from_secs(2));
        let ipc_opts = ipc::ConnectOptions::default()
            .credentials("me", PASSWORD)
            .connect_timeout(Duration::from_secs(2));
        let left = freed_with_password(|| {
            // Port 1: nothing listens, so each connect fails after the copy
            // is made and handed to the C side.
            let q_err = q::Connection::connect(rt, "127.0.0.1:1", &q_opts).unwrap_err();
            assert_eq!(q_err.code(), ErrorCode::Io, "{q_err}");
            let ipc_err = ipc::Connection::connect(rt, "127.0.0.1:1", &ipc_opts).unwrap_err();
            assert_eq!(ipc_err.code(), ErrorCode::Io, "{ipc_err}");
        });
        assert_eq!(left, 0, "freed blocks still holding the password");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_password_refused_for_a_nul_is_wiped() {
    Runtime::scope(|rt| {
        let left = freed_with_password(|| {
            let opts = q::ConnectOptions::default().credentials("me", "pw-wipe-7f3c9a1e\0tail");
            let err = q::Connection::connect(rt, "127.0.0.1:1", &opts).unwrap_err();
            assert_eq!(err.code(), ErrorCode::Domain, "{err}");
            assert!(!err.to_string().contains(PASSWORD), "{err}");
        });
        assert_eq!(left, 0, "freed blocks still holding the password");
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_server_password_is_wiped_from_the_options_and_the_copies_serve_makes() {
    let left = freed_with_password(|| {
        let opts = ipc::ServeOptions::default().password(PASSWORD);
        let replaced = opts.clone().password("another");
        let q_opts = q::ServeOptions::default().password(PASSWORD);
        let shown = format!("{opts:?} {replaced:?} {q_opts:?}");
        assert!(
            shown.contains("<redacted>") && !shown.contains(PASSWORD),
            "{shown}"
        );
    });
    assert_eq!(left, 0, "freed blocks still holding the password");

    Runtime::scope(|rt| {
        let poll = rt.poll()?;
        let opts = ipc::ServeOptions::default().password(PASSWORD);
        let q_opts = q::ServeOptions::default().password(PASSWORD);
        let port = free_port(PASSWORD_WIPE_PORTS);
        let second = free_port(PASSWORD_WIPE_PORTS);
        let left = freed_with_password(|| {
            // The native server's password is its listener's, the first q
            // server's the runtime's, and the second q server compares its
            // own with that.
            let _server = poll.ipc().serve("127.0.0.1:0", &opts).unwrap();
            let _first = poll.q().serve(("127.0.0.1", port), &q_opts).unwrap();
            let _second = poll.q().serve(("127.0.0.1", second), &q_opts).unwrap();
        });
        assert_eq!(left, 0, "freed blocks still holding the password");
        Ok(())
    })
    .unwrap();
}
