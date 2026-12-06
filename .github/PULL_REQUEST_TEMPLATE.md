## What and why

<!-- What was wrong or missing, and what this change does about it. Link the issue: Fixes #123 -->

## How it was tested

<!-- The test added or changed, or the command you ran and what it showed. -->

## Checklist

- [ ] `cargo fmt --all -- --check` and `cargo clippy --workspace --all-targets -- -D warnings` are clean
- [ ] `cargo test --workspace` passes, with a test added or changed for a change in behaviour
- [ ] The changelog has an entry under `## Unreleased`, or the PR carries the `skip-changelog` label (CI, docs, repository upkeep)
- [ ] A change to the public API says so in the changelog entry, and says whether it breaks existing code
- [ ] If the vendored core or rayforce-q moved: the submodule and the `CORE_VERSION` / `CORE_COMMIT` constants moved together (`./scripts/check-vendored-pin.sh`)
