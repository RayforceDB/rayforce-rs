# What to rework when rust-version is raised

`rust-version` is 1.85 and moves only by decision. Code that works around the current minimum links here, so whoever
raises it finds every workaround in one place. Before raising it, work through each item and tick it off.

- [ ] Narrowing `TryFrom<Value> for Value<K>` is generated per kind by a macro, because 1.83 rejects the blanket
      `impl<K: Typed> TryFrom<Value> for Value<K>` with E0119; 1.96.1 accepts it. Collapse the macro into the blanket
      impl once the minimum accepts it.
- [ ] Edition 2024 needs 1.85, the minimum since jiff 1. Moving to it is a decision of its own. Three things change with it:
      - `unsafe_op_in_unsafe_fn` is on by default. The crate already denies it, so nothing changes there.
      - `extern` blocks must be written `unsafe extern`, in the bindgen output and in the hand-written `extern "C"`
        block in `rayforce-sys`.
      - Doctests are merged into one process by default. The core allows one runtime per process, so doctests that
        start a scope must opt out (`standalone_crate`), or the merged run fails.

It exists before the 2.0 work that adds the macro, so its comment can link here.
