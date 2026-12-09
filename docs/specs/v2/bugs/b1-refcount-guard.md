# fix(value): guard the reference count before every retain (#25)

The repair for #25, shipped in 2.0.0. There is no 1.x patch release; 2.0 is the first stable line.

The binding takes a reference in two places, and both call `ray_retain` without looking at the count:
- `Clone for Value` (`rayforce/src/value.rs:307`)
- `Value::from_borrowed` (`rayforce/src/value.rs:83`), which every read of a borrowed object goes through

The fix:
- Both go through one helper. It reads the 32-bit count before the increment and aborts the process when the count
  is at or above a pinned margin below `u32::MAX`, as `std::sync::Arc::clone` does near `isize::MAX`.
- The margin is a named constant. It leaves room for retains that other threads make through the core's atomic path
  (`ray_retain` uses an atomic increment when `ray_rc_sync` is set), so a check that passes cannot be overtaken into
  a wrap by concurrent retains.
- The check runs before `ray_retain`. A refused acquire therefore changes no count and creates no `Value`, which is
  the invariant the report asks for.
- Abort rather than panic, as in `Arc`. A panic can be caught and the loop resumed; an abort cannot.
- The helper skips what `ray_retain` itself skips: a null pointer, error objects and arena objects.

Test: a unit test inside the crate. It reruns its own test binary as a child process, filtered to a case that sets an
object's count just under the margin through the raw bindings' header field, then clones once. The parent expects
the child to die by abort. Unit tests can reach the object's pointer, which integration tests cannot, and they can
use `rayforce_sys` directly, which stays a normal dependency after 2.0 drops the `sys` re-export.

A guard inside `ray_retain` itself would also cover the core's other callers. That is the core's call, and it is not part of this fix.

Blocks: nothing. It lands before the 2.0 refactor specs.
