# rayforce 2.0 specs

The 2.0 release makes the crate's API idiomatic Rust, keeping names as close to the core's as Rust allows. It
follows the runtime lifecycle work of #78, #84 and #86, and ships everything breaking in one major release.

## How the work lands

- The four bug fixes go to `dev` as pull requests of their own, before the redesign starts.
- The redesign lives on the long-lived branch `feat/api-v2`. Each spec, or each delivery part of a spec, is one pull
  request into `feat/api-v2`, squash-merged.
- `dev` is merged into `feat/api-v2` after each bug fix lands and whenever `dev` moves.
- When every spec has landed, `feat/api-v2` merges into `dev` with a merge commit, not a squash, and `dev` is released
  as 2.0.0.
- Every pull request adds its CHANGELOG entry under "Unreleased", in the repo's `**Breaking:**` form where it breaks
  callers.

## Bug fixes, into `dev` first

| Fix | What it fixes |
|---|---|
| [B1](bugs/b1-refcount-guard.md) | #25: a `Value` clone can wrap the core's 32-bit reference count from safe code |
| [B2](bugs/b2-lossless-string-element.md) | Reading a string-vector element rewrites non-UTF-8 bytes |
| [B3](bugs/b3-dict-bad-input.md) | `Value::dict` panics on a key and value count mismatch |
| [B4](bugs/b4-typed-null.md) | `Value::typed_null` panics for every type |

## Specs, in order

| Spec | Subject | Delivery |
|---|---|---|
| [S04](04-groundwork-doctests-lints.md) | Docs-site examples compiled as doctests, the lint table, SAFETY comments | 3 PRs |
| [S05](05-error-type.md) | One opaque `Error`, shaped like `std::io::Error` | 1 PR |
| [S06](06-runtime-bound-entry-points.md) | Engine calls take the runtime token | 1 PR |
| [S07](07-value-kinds-and-conversions.md) | `Value<K>` kinds, std conversions, the `Type` enum | 3 PRs |
| [S08](08-element-values-nulls-text-time.md) | Core-faithful element types, explicit text, time newtypes, jiff | 3 PRs |
| [S09](09-plain-data-expressions.md) | Expressions are plain data, built without a runtime; closes #26 | 1 PR |
| [S10](10-lambda.md) | `Lambda` is a value kind, called with plain Rust arguments | 1 PR |
| [S11](11-ipc-and-q-connections.md) | One module per protocol, one `connect` with options, no lifetimes | 2 PRs |
| [S12](12-docs-audit-release.md) | Every public item documented, then the 2.0.0 release | per area, then release |

Each spec's "Further Notes" lists what it depends on and blocks. S09 and S11 can run in parallel once S08 has landed.
S10 runs after S11, because both touch the runtime and the lifecycle tests.

The numbering starts at S04 because the first three slots went to the bug fixes while the plan was drafted.

## Related

- [What to rework when rust-version is raised](rust-version-checklist.md), linked from every minimum-Rust workaround.
- RayforceDB/rayforce#2520: the core stores a null sentinel without its flag, so a stored `i64::MIN` later turns
  null. Until the core fixes it, 2.0 refuses to write any value the core would read as null.
