# fix(value): Value::typed_null panics for every type

`Value::typed_null(abs_type)` (`rayforce/src/scalars.rs:122`) passes the positive type code, as its doc comment asks
("e.g. `sys::RAY_I64`"), to `ray_typed_null`. The core rejects any code `>= 0` with
`type: typed_null: expects a negative atom type tag` (`src/vec/atom.c:198`), and the wrapper's `own` turns that error
into a panic. So `Value::typed_null(sys::RAY_I64 as i8)` panics for every type. No test calls it; the `typed_nulls`
test builds nulls from `i64::MIN` and the like instead.

Expected: a typed null atom of the requested type. The fix negates the code before the call, and reports a non-atom
code as an error rather than panicking.

Test: a typed null of each atom type, bool and u8 included, reads as null through `is_atom_null`.

Blocks [S07](../07-value-kinds-and-conversions.md) (Value kinds and conversions), which replaces the `i8` argument with `Type`.
