//! `from_table` reserves room for a table's rows only once a row has read,
//! and a reservation the allocator refuses does not abort. A parted table
//! counts the rows of every partition, more than memory may hold, and
//! refuses row 0 when `T` names one of its columns: reserving first would
//! ask for all that room just to answer `Type`. A reservation refused after
//! row 0 leaves the rows to grow one by one, so a later row's error still
//! answers.
//!
//! Its own test binary on purpose: it installs a recording global allocator,
//! which every test in a binary would share, and which refuses large
//! requests when a test asks it to. It records and refuses on the scope's
//! thread only, because other threads allocate meanwhile.
#![cfg(feature = "serde")]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::mem::size_of;

use rayforce::io::{Parted, Splayed};
use rayforce::serde::from_table;
use rayforce::types::Table;
use rayforce::{ErrorCode, Runtime, Value};
use serde::Deserialize;

struct Recording;

thread_local! {
    /// The largest request on this thread. A const initializer and no
    /// destructor, so reading it never allocates, from inside the allocator
    /// either.
    static LARGEST: Cell<usize> = const { Cell::new(0) };
    /// The size from which a request on this thread is refused, as an
    /// allocator out of memory refuses it.
    static REFUSED_FROM: Cell<usize> = const { Cell::new(usize::MAX) };
}

/// Record a request of `size` bytes, and say whether it is refused.
fn record_refused(size: usize) -> bool {
    LARGEST.with(|n| n.set(n.get().max(size)));
    REFUSED_FROM.with(|from| size >= from.get())
}

// SAFETY: forwards every call to `System` unchanged, or answers null, an
// allocation's refusal; the record is a side effect on thread-local `Cell`s,
// which neither allocate nor panic.
unsafe impl GlobalAlloc for Recording {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if record_refused(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract for `alloc`, passed on.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's contract for `dealloc`, passed on.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if record_refused(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract for `alloc_zeroed`, passed on.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if record_refused(new_size) {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract for `realloc`, passed on.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Recording = Recording;

/// The largest request `f` makes of Rust's allocator on this thread.
fn largest_in<R>(f: impl FnOnce() -> R) -> (usize, R) {
    LARGEST.with(|n| n.set(0));
    let r = f();
    (LARGEST.with(Cell::get), r)
}

/// What `f` answers when this thread's allocator refuses every request of
/// `size` bytes or more.
fn refusing_from<R>(size: usize, f: impl FnOnce() -> R) -> R {
    REFUSED_FROM.with(|from| from.set(size));
    let r = f();
    REFUSED_FROM.with(|from| from.set(usize::MAX));
    r
}

/// A row far larger than its one cell, so that room for a table's rows
/// outweighs anything else the read allocates.
#[derive(Debug, Deserialize)]
struct Px {
    #[expect(dead_code, reason = "each read fails")]
    px: f64,
    #[expect(dead_code, reason = "only its size counts")]
    #[serde(skip)]
    pad: [[u8; 32]; 32],
}

#[test]
fn a_parted_table_refused_at_row_0_reserves_no_room_for_its_rows() {
    let db = std::env::temp_dir().join(format!("rayforce_rs_serde_alloc_{}", std::process::id()));
    std::fs::remove_dir_all(&db).ok();
    std::fs::create_dir_all(&db).unwrap();
    Runtime::scope(|rt| {
        let day: Value<Table> = rt.eval("(table [px] (list [1.5 2.5]))")?.try_into()?;
        Splayed::in_db(&db).save(&day, "2024.01.15/trades")?;
        Splayed::in_db(&db).save(&day, "2024.01.16/trades")?;
        let t = Parted::in_db(&db).load(rt, "trades")?;
        // The rows of both partitions.
        assert_eq!(t.nrows(), 4);
        let (largest, read) = largest_in(|| from_table::<Px>(&t));
        let err = read.unwrap_err();
        assert_eq!(err.code(), ErrorCode::Type, "{err}");
        let room = t.nrows() * size_of::<Px>();
        assert!(
            largest < room,
            "asked for {largest} bytes; room for every row is {room}"
        );
        Ok(())
    })
    .unwrap();
    std::fs::remove_dir_all(&db).ok();
}

#[test]
fn a_refused_reservation_still_answers_a_later_rows_error() {
    Runtime::scope(|rt| {
        // Row 0 reads; row 2's null is refused by a field that is no `Option`.
        let t: Value<Table> = rt
            .eval("(table [px] (list [1.5 2.5 0Nf 4.5]))")?
            .try_into()?;
        let room = t.nrows() * size_of::<Px>();
        let err = refusing_from(room, || from_table::<Px>(&t)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Domain, "{err}");
        assert!(err.to_string().contains("row 2"), "{err}");
        Ok(())
    })
    .unwrap();
}
