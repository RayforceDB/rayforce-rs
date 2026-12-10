//! Building a value requires a live `Runtime`.
//!
//! Its own test binary on purpose: this is about a process where no runtime was
//! ever created, which cannot be arranged in a file that also runs tests that
//! build one.
//!
//! Nothing here used to fail. `ray_alloc` lazily mmaps a thread-local heap when
//! none exists (core `heap.c:1386-1390`), so a constructor with no runtime
//! quietly allocated into an orphan heap instead of crashing — which is why the
//! hole survived so long.

mod support;

#[test]
#[should_panic(expected = "Value::try_from requires a live Runtime")]
fn an_atom_cannot_be_built_without_a_runtime() {
    assert!(!support::runtime_on_this_thread());
    let _ = rayforce::Value::try_from(41i64);
}

#[test]
#[should_panic(expected = "Value::try_from requires a live Runtime")]
fn a_symbol_cannot_be_built_without_a_runtime() {
    // The sharp case: symbols are runtime-scoped, so with no symbol table to
    // intern into this returned an *empty* symbol — "hello" silently dropped on
    // the floor, no error anywhere.
    assert!(!support::runtime_on_this_thread());
    let _ = rayforce::Value::try_from(rayforce::text::sym("hello"));
}

#[test]
#[should_panic(expected = "Value::deserialize requires a live Runtime")]
fn bytes_cannot_be_read_back_without_a_runtime() {
    assert!(!support::runtime_on_this_thread());
    let _ = rayforce::Value::deserialize(&[0u8; 16]);
}
