# What to rework when rust-version is raised

`rust-version`, in the workspace `Cargo.toml`, moves only by decision. Code that works around the current minimum links here, so whoever
raises it finds every workaround in one place. Before raising it, work through each item and tick it off.

- [ ] Edition 2024 needs 1.85, which jiff 1 needs too. Moving to it is a decision of its own. What changes with it:
      - `unsafe_op_in_unsafe_fn` is on by default. The crate already denies it, so nothing changes there.
      - `extern` blocks must be written `unsafe extern`, in the bindgen output and in the hand-written `extern "C"`
        block in `rayforce-sys`.
      - Doctests are merged into one process by default. The core allows one runtime per process, so doctests that
        start a scope must opt out (`standalone_crate`), or the merged run fails.
