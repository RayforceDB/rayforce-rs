//! A failed type check allocates nothing, so trying one kind after another
//! costs a comparison each.
//!
//! Its own test binary on purpose: it installs a counting global allocator,
//! which every test in a binary would share. It counts on the scope's thread
//! only, because other threads allocate meanwhile.

mod support;

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use rayforce::types::{List, Table, Vector, I64};
use rayforce::{q, ErrorCode, Runtime, Value};
use support::wire::{dict, frame, long_vec, table, RESPONSE};

struct Counting;

thread_local! {
    /// Allocations made on this thread. A const initializer and no destructor,
    /// so reading it never allocates, from inside the allocator either.
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: forwards every call to `System` unchanged; the count is a side
// effect on a thread-local `Cell`, which neither allocates nor panics.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        // SAFETY: the caller's contract for `alloc`, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract for `dealloc`, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        // SAFETY: the caller's contract for `alloc_zeroed`, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATIONS.with(|n| n.set(n.get() + 1));
        // SAFETY: the caller's contract for `realloc`, passed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// How many allocations `f` makes on this thread.
fn allocations_in(f: impl FnOnce()) -> usize {
    let before = ALLOCATIONS.with(Cell::get);
    f();
    ALLOCATIONS.with(Cell::get) - before
}

#[test]
fn a_failed_type_check_allocates_nothing() {
    Runtime::scope(|_rt| {
        let atom = Value::try_from(7)?;
        let vector: Value = Value::try_from([1.5f64])?;
        let n = allocations_in(|| {
            let sym = String::try_from(&atom);
            let narrowed = <&Value<Vector<I64>>>::try_from(&vector);
            assert_eq!(sym.map_err(|e| e.code()), Err(ErrorCode::Type));
            assert_eq!(narrowed.map_err(|e| e.code()).err(), Some(ErrorCode::Type));
            assert!(vector.downcast_ref::<Table>().is_none());
        });
        assert_eq!(n, 0, "a failed type check allocated");
        Ok(())
    })
    .unwrap();
}

#[test]
fn refusing_a_keyed_table_as_a_list_allocates_nothing() {
    Runtime::scope(|rt| {
        // A keyed table: a dict from a key table to a value table.
        let keyed = dict(
            table(&["k"], &[long_vec(&[1, 2])]),
            table(&["a"], &[long_vec(&[3, 4])]),
        );
        let keyed = q::decode_response(rt, &frame(RESPONSE, &keyed))?;
        let n = allocations_in(|| {
            let refused = <&Value<List>>::try_from(&keyed);
            assert_eq!(refused.map_err(|e| e.code()).err(), Some(ErrorCode::Type));
        });
        assert_eq!(n, 0, "refusing a keyed table allocated");
        Ok(())
    })
    .unwrap();
}
