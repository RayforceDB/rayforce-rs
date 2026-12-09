# docs: document every public item, and release 2.0.0

## Problem Statement

The maintainer's requirement: every public API must be documented in a way that is easy for a new person using this
crate to understand the behaviour, with edge cases and examples, just like the standard Rust library.

The crate is not there today. Public items ship without a doc comment, about 45 functions can panic with no
`# Panics` section, and fallible functions rarely say how they fail. The model a newcomer most needs (one runtime per
process, living on its scope's thread; which calls take the runtime; how a value becomes a table or a vector; what a
null looks like) is spread across module comments, the docs site and the CHANGELOG.

Release 1.x went out too early. 2.0 is the first stable release, and it breaks most of the API across [S05](05-error-type.md) to [S11](11-ipc-and-q-connections.md). A
1.x user upgrading needs one place that maps each old call to its new form. The docs site also repeats the API
reference in prose, so the two drift apart.


## Solution

Every public item is documented the way the standard library documents its own: what it does, its edge cases, how it
fails, when it panics, and an example that runs as a test. A missing doc comment fails CI. The crate's front page
explains the model in one place, and each public module has an overview.

The CHANGELOG gets a "Migrating from 1.x" section with a before and after for every break, assembled from the
`**Breaking:**` entries each earlier spec wrote. The README and the docs site link to docs.rs for the API reference
and keep only the guide. Then 2.0.0 is released through the repo's own release flow.

## User Stories

1. As a newcomer, I want the crate's front page to explain the scope, its thread and the runtime token, so that I understand why my closure runs on another thread before I hit it.
2. As a newcomer, I want the front page to explain values, kinds and conversions, so that I know how an `eval` result becomes a table or a vector.
3. As a newcomer, I want the front page to explain nulls and the element newtypes, so that I know an `I64` is the core's i64, why the only way out is `.get()` returning `Option`, and why turning a native value the core reserves for null into a newtype is refused.
4. As a newcomer, I want the front page to explain errors and codes, so that I know what to match on.
5. As a user, I want every public type, function, method, trait and module to have a doc comment, so that docs.rs answers my question without the source.
6. As a user, I want each function's docs to state its edge cases (empty input, nulls, a closed event loop, a value of the wrong kind), so that I do not discover them in production.
7. As a user, I want a runnable example on every public function that has behaviour, so that I can see a call and its result.
8. As a user, I want every example to run as a test, so that it is correct for the version I read.
9. As a user, I want an `# Errors` section on every fallible function, naming the codes it returns, so that I know which arms to write.
10. As a user, I want a `# Panics` section on every function that can panic, linking to the runtime's panic rule, so that I know before I call it.
11. As a user of the IPC and q modules, I want each module page to explain the protocol, the connection lifecycle and the event loop, so that I can serve or subscribe without reading the tests.
12. As a user of the expressions module, I want its page to explain names, columns, globals and literals, so that I know what `col` resolves to.
13. As a user on docs.rs, I want every feature documented, with items behind a feature marked as such, so that I know which ones the `jiff` and `chrono` features add.
14. As a 1.x user, I want a migration section with a before and after for every break, so that I can upgrade call by call.
15. As a 1.x user, I want the migration section to name the renamed items (`Fn` to `Lambda`, `RayError` to `Error`, `TcpClient` to `ipc::Connection`, `QConnection` to `q::Connection`) and the element reads that became newtypes (`as_i64` to `I64::try_from(&v)?.get()`, `as_slice::<i64>()` to `as_slice() -> &[I64]`, the `*_slice` and `*_vec` time and GUID methods to `Value<Vector<Timestamp>>` and the like), so that a search for the old name finds the new one.
16. As a 1.x user of the `chrono` feature, I want the CHANGELOG to say that `jiff` is now the default and `chrono` is deprecated and opt-in, so that my build does not lose conversions without warning.
17. As a reader of the docs site, I want its pages to link to docs.rs for the API reference, so that the site and the reference cannot disagree.
18. As a reader of the README, I want it to say that 2.0 is the first stable release, so that I know what the version promises.
19. As a maintainer, I want a missing doc comment to fail CI, so that the next public item cannot ship undocumented.
20. As a maintainer, I want the crate-level lint allowances added in [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table) removed, so that every lint applies to the final API.
21. As a maintainer, I want clippy to protect the exported API again after the release, so that a later change does not break it by accident.
22. As a maintainer, I want every code comment about a minimum-Rust workaround to link the [rust-version checklist](rust-version-checklist.md), so that raising the minimum finds them all.
23. As a maintainer, I want cargo-semver-checks run against 1.8.0 before the release, so that the release pull request shows the breaks it found.
24. As a maintainer, I want 2.0.0 released through `make release` and `make ship`, so that the version, the CHANGELOG and the tag move together as for every release.

## Implementation Decisions

- `missing_docs` becomes `deny` for the `rayforce` crate. Every crate-level allowance [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site
  examples as doctests, lint table) added with a reason naming this spec is removed, and the warnings are fixed. The
  generated bindings crate stays outside the rule.
- The clippy configuration sets `avoid-breaking-exported-api` back to `true`.
- The standard for a doc comment is the standard library's. A summary line; a paragraph on behaviour when the summary
  is not enough; edge cases called out; `# Errors` listing codes; `# Panics` linking to the runtime's panic rule; an
  example that runs. `no_run` only where the example needs a server, with a sentence saying so.
- The crate front page covers, in order: the runtime and its scope thread, the runtime token, values and kinds,
  conversions, nulls, text (symbols and strings), errors, and where to go next (the module pages and the docs site).
- Each public module gets an overview page: IPC, q, env and expressions.
- docs.rs metadata builds all features, and rustdoc marks each item that needs a feature.
- The `jiff` feature is the default. `chrono` stays as an opt-in feature, documented as deprecated in the CHANGELOG,
  the README and its own docs. Cargo cannot mark a feature deprecated in a way a downstream build sees, so the docs
  carry it. Removing `chrono` is a breaking change for a later major.
- The CHANGELOG's `## Unreleased` gains a "Migrating from 1.x" section that groups the breaks by area (runtime, values,
  errors, expressions, lambdas, IPC and q) and gives a before and after for each.
- The README and the docs site keep the guide pages and replace any per-function reference with a link to the item
  on docs.rs.
- the [rust-version checklist](rust-version-checklist.md) lives beside these specs, and [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions)'s macro
  comment links it. This spec only checks that every minimum-Rust workaround in the code links [the rust-version checklist](rust-version-checklist.md).
- Every spec before this one adds its CHANGELOG entries in the repo's existing form: a bold `**Breaking:**` bullet
  under `### Changed` for each break, as the 1.x entries do. This spec groups those entries into the migration
  section; it does not invent entries the specs left out.
- 1.x gets no further releases. 2.0 is the first stable release, and the README and CHANGELOG say so.
- The release runs `make release VERSION=2.0.0`, then `make ship` once dev carries the version. The cargo-semver-checks
  report against 1.8.0 goes into the release pull request's description.

## Testing Decisions

- Every example in a doc comment is a doctest and runs, or compiles where marked `no_run`.
- `make check` builds the docs with warnings denied, so a broken intra-doc link or a missing doc comment fails it.
- `make docs-build` builds the docs site with warnings denied, as CI does.
- `make ci` passes on the release branch before `make release`.
- Prior art: the doctests that [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table) brought in, and the
  existing doc examples on the runtime, IPC and q modules.

## Out of Scope

- New features or API changes. A gap the audit finds in the API goes back to the spec that owns that area.
- Redesigning the docs site beyond linking to docs.rs.
- Patch releases on 1.x.
- Raising the minimum Rust. The [rust-version checklist](rust-version-checklist.md) records what to do when that happens.

## Further Notes

- Depends on: [S04](04-groundwork-doctests-lints.md) (Groundwork: docs-site examples as doctests, lint table), [S05](05-error-type.md) (Error type), [S06](06-runtime-bound-entry-points.md) (Runtime-bound
  entry points), [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), [S08](08-element-values-nulls-text-time.md) (Element values: nulls, text, time), [S09](09-plain-data-expressions.md) (Plain-data
  expressions), [S10](10-lambda.md) (Lambda), [S11](11-ipc-and-q-connections.md) (IPC and q connections), the bug fixes [B1](bugs/b1-refcount-guard.md) (#25, reference count guard), [B2](bugs/b2-lossless-string-element.md)
  (lossless string element read), [B3](bugs/b3-dict-bad-input.md) (`Value::dict` reports bad input) and [B4](bugs/b4-typed-null.md) (`Value::typed_null` panics for every
  type), and the [rust-version checklist](rust-version-checklist.md).
- Blocks: nothing. This is the last spec before 2.0.0.
- Each earlier spec documents what it touches as it lands. This spec audits the whole public API at the end, so
  nothing is missed between specs.

### Delivery

Several pull requests, then the release:

1. One docs pull request per area (runtime and errors; values and element types; expressions and lambdas; IPC and
   q), each removing the [S04](04-groundwork-doctests-lints.md) allowances for its modules. Seam: `make check` with the allowances gone for that area.
2. The front page, the migration section and the README and docs-site links. Seam: `make docs-build` and the
   doctests.
3. The release pull request: `missing_docs` to `deny`, `avoid-breaking-exported-api` back to `true`, the
   cargo-semver-checks report in its description, then `make release VERSION=2.0.0` and `make ship`. Seam: `make ci`.
