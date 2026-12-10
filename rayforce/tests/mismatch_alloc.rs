//! A failed type check allocates nothing, so trying one kind after another
//! costs a comparison each.
//!
//! Its own test binary on purpose: it installs a counting global allocator,
//! which every test in a binary would share. It counts on the scope's thread
//! only, because other threads allocate meanwhile.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use rayforce::types::{List, Table, Vector, I64};
use rayforce::{q, ErrorCode, Runtime, Value};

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

/// A q-wire vector: its type, no attributes, its length, then `body`.
fn q_vec(ty: u8, len: i32, body: &[u8]) -> Vec<u8> {
    let mut b = vec![ty, 0];
    b.extend_from_slice(&len.to_le_bytes());
    b.extend_from_slice(body);
    b
}

/// A q table of one column `name` holding the longs `vals`: type 98, then
/// a dict (99) from a symbol vector (11) to a general list (0) of columns.
fn q_table(name: &str, vals: [i64; 2]) -> Vec<u8> {
    let names = q_vec(11, 1, format!("{name}\0").as_bytes());
    let longs: Vec<u8> = vals.iter().flat_map(|v| v.to_le_bytes()).collect();
    let cols = q_vec(0, 1, &q_vec(7, 2, &longs));
    [&[98, 0, 99][..], &names, &cols].concat()
}

#[test]
fn refusing_a_keyed_table_as_a_list_allocates_nothing() {
    Runtime::scope(|rt| {
        // A keyed table: a dict (99) from a key table to a value table, in a
        // little-endian response frame.
        let body = [&[99][..], &q_table("k", [1, 2]), &q_table("a", [3, 4])].concat();
        let size = u32::try_from(8 + body.len()).expect("a short frame");
        let frame = [&[1, 2, 0, 0][..], &size.to_le_bytes(), &body].concat();
        let keyed = q::decode_response(rt, &frame)?;
        let n = allocations_in(|| {
            let refused = <&Value<List>>::try_from(&keyed);
            assert_eq!(refused.map_err(|e| e.code()).err(), Some(ErrorCode::Type));
        });
        assert_eq!(n, 0, "refusing a keyed table allocated");
        Ok(())
    })
    .unwrap();
}
