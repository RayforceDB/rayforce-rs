//! `collect` and `extend` of a fixed-width vector gather the elements on the
//! stack, a chunk at a time, and hand each chunk to the core: the vector's
//! memory is the core's, and Rust's allocator holds no copy of it.
//!
//! Its own test binary on purpose: it installs a counting global allocator,
//! which every test in a binary would share. It counts on the scope's thread
//! only, because other threads allocate meanwhile.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use rayforce::types::{Vector, WithCapacity, I64};
use rayforce::{Runtime, Value};

struct Counting;

thread_local! {
    /// Bytes requested on this thread. A const initializer and no
    /// destructor, so reading it never allocates, from inside the allocator
    /// either.
    static BYTES: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: forwards every call to `System` unchanged; the count is a side
// effect on a thread-local `Cell`, which neither allocates nor panics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        BYTES.with(|n| n.set(n.get() + layout.size()));
        // SAFETY: the caller's contract for `alloc`, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract for `dealloc`, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        BYTES.with(|n| n.set(n.get() + layout.size()));
        // SAFETY: the caller's contract for `alloc_zeroed`, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        BYTES.with(|n| n.set(n.get() + new_size));
        // SAFETY: the caller's contract for `realloc`, passed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// The bytes `f` asks Rust's allocator for on this thread.
fn bytes_in<R>(f: impl FnOnce() -> R) -> (usize, R) {
    let before = BYTES.with(Cell::get);
    let r = f();
    (BYTES.with(Cell::get) - before, r)
}

const N: i64 = 1_000_000;
/// Far below the 8 MB of the million cells a copy would take.
const BUDGET: usize = 64 * 1024;

fn elements() -> impl Iterator<Item = I64> {
    (0..N).map(|x| I64::try_from(x).unwrap_or(I64::NULL))
}

#[test]
fn collect_and_extend_of_a_million_take_no_copy_from_rusts_allocator() {
    Runtime::scope(|_rt| {
        let (collected, v) = bytes_in(|| elements().collect::<Value<Vector<I64>>>());
        assert_eq!(v.len(), 1_000_000);
        assert!(collected < BUDGET, "collect took {collected} bytes");
        let mut w: Value<Vector<I64>> = Value::with_capacity(0);
        let (extended, ()) = bytes_in(|| w.extend(elements()));
        assert_eq!(w.len(), 1_000_000);
        assert!(extended < BUDGET, "extend took {extended} bytes");
        assert_eq!(w.get(999_999).and_then(I64::get), Some(999_999));
        Ok(())
    })
    .unwrap();
}
