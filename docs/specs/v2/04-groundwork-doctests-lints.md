# test(docs): compile every docs-site example, and add the workspace lint table

## Problem Statement

The docs site has 184 Rust examples across 36 pages, and nothing compiles them. At least one is already broken: the
`within` example in the expressions guide applies `?` to a method that returns an expression, not a `Result`. Release
2.0 renames or reshapes most of the public API. If the examples stay outside the build, every rename leaves broken
docs behind, and nobody finds out until a reader copies one.

Getting the pages into the build is not a matter of one include per page. 28 of the 184 blocks sit inside `!!!`
admonitions, and rustdoc does not see a fenced block indented under one: where a blank line precedes the fence, the
block becomes an indented code block holding a literal "```rust" line. MkDocs renders rustdoc's hidden `# ` lines as
visible text, so the setup a block needs to compile would show on the site. The site's fence parser does not read
`rust,no_run`; the IPC page already shows "```rust,no_run" as paragraph text. And the temporal page imports `chrono`,
which the CI leg that builds without default features does not have.

The workspace also has no lint configuration. Clippy runs with its defaults under `-D warnings`. Of the crate's 162
`unsafe` blocks, 143 carry no comment saying why they are sound. Nothing enforces documentation on public items, so a
new public function can ship with no doc comment and CI stays green. The crate docs still point to a `PLAN.md` that
does not exist.

## Solution

Every Rust example on the docs site compiles as part of the test suite, and runs where it can. An example that needs
a live server compiles without running. An example that shows a mistake is checked as one that must fail to compile.
A block rustdoc cannot see fails the build, and so does a page nobody wired in. The site renders the same blocks
without the hidden setup lines.

The `rayforce` crate gets a lint table and a clippy configuration. Each `unsafe` block carries a `SAFETY:` comment
naming the invariant it relies on, and holds one unsafe operation. From here on, a later spec that breaks a docs
example fails CI until it fixes that example.

## User Stories

1. As a reader of the docs site, I want every example to compile against the crate version the site documents, so that I can copy one and build on it.
2. As a reader, I want examples that need a running server to be marked as such, so that I know why one does not run on its own.
3. As a reader, I want examples that show a mistake to be checked as mistakes, so that the error the page describes is the error the compiler gives.
4. As a reader, I want the site to show each example without the hidden setup lines rustdoc needs, so that the page reads as the code I would write.
5. As a reader, I want an example inside a note or warning box compiled like any other, so that the boxed examples are as trustworthy as the rest.
6. As a contributor renaming a public item, I want CI to list every docs example the rename breaks, so that I fix them in the same pull request.
7. As a contributor adding a docs page with Rust on it, I want the build to fail if the page's examples are not compiled, so that a page cannot slip past the check.
8. As a contributor, I want the build to fail when a page has more Rust blocks than rustdoc ran, so that a block hidden by indentation cannot slip past either.
9. As a contributor, I want an example that needs an optional feature to compile only when that feature is on, so that the build without default features still passes.
10. As a maintainer, I want the docs-site check to run in the same `make` target CI runs, so that a local run and CI agree.
11. As a maintainer, I want one lint table for the `rayforce` crate, so that its rules live in one place.
12. As a maintainer, I want the generated bindings crate left out of that table, so that bindgen output does not need docs, `Debug` or unsafe-op markers it cannot have.
13. As a maintainer, I want pedantic clippy lints on by default, so that the 2.0 work sees every idiom warning while API breaks are still allowed.
14. As a maintainer, I want clippy to suggest API-breaking fixes during 2.0, so that the major release takes them instead of a later one.
15. As a reviewer of unsafe code, I want every `unsafe` block to state the invariant it relies on, so that I can check the claim against the code next to it.
16. As a reviewer, I want one unsafe operation per block, so that each `SAFETY:` comment covers one claim.
17. As a reviewer, I want the body of an `unsafe fn` to mark its unsafe operations explicitly, so that an unsafe call inside one is never implicit.
18. As a maintainer, I want `unwrap`, `expect` and `panic!` flagged in library code, so that every remaining panic there is deliberate and says why.
19. As a test author, I want `unwrap`, `expect` and indexing allowed in tests, examples, benches and the shared test support code, so that a test asserting a shape stays readable.
20. As a maintainer, I want long functions flagged at 70 lines, so that a function that no longer fits on a screen gets a second look.
21. As a maintainer, I want a public item with no doc comment to raise a warning, so that the documentation work in [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release) starts from a complete list.
22. As a user of the crate, I want every public type to implement `Debug`, so that I can derive `Debug` on my own types that hold one.
23. As a reader of the crate docs, I want no link to a file that does not exist, so that the front page does not send me to a missing `PLAN.md`.

## Implementation Decisions

- The docs-site pages compile as doctests. Each page with Rust on it is pulled into the crate's doctest run under
  `cfg(doctest)`, so its fenced Rust blocks run through rustdoc like any other doc example.
- A page whose blocks need an optional feature is included under that feature's `cfg`. Today that is the temporal
  page and `chrono`. The CI leg without default features then skips it instead of failing.
- Blocks inside admonitions are reshaped so rustdoc sees them: the fence sits directly under the admonition line, with
  no blank line in between, and in the indentation both rustdoc and the site's fence parser accept. A probe against
  both tools picks the exact form before the pages are edited.
- One info-string form for block attributes (`no_run`, `compile_fail`, `ignore`), chosen by a probe so that rustdoc
  and the site's fence parser both accept it. `make docs-build` gates it: a page whose attribute leaks into the
  rendered text fails the site build.
- The site strips hidden `# ` lines from Rust fences when it renders, through a small MkDocs hook. The pages keep
  them, because rustdoc needs them.
- Coverage is checked twice:
  - per page, a test compares the pages the doctest run includes with the pages on disk that hold a Rust fence. A
    page with no Rust (the licence, the changelog) is not counted. An include that names a missing page fails too.
  - per block, the same test counts the fenced Rust blocks on each page and compares the count with the doctests
    rustdoc reports for that page. A mismatch fails, so a block rustdoc did not see cannot pass unnoticed.
- Each docs block gets the attribute that fits it: plain (compiles and runs), `no_run` (needs a server or a file it
  cannot have), `compile_fail` (shows a mistake), or not Rust at all.
- Blocks that fail today are fixed against the current API here, the `within` example included. Later specs update
  the blocks their own changes break.
- The crate docs lose the sentence pointing to `PLAN.md`.
- Only the `rayforce` crate takes the lint table. `rayforce-sys` holds bindgen output, which the table would break:
  `unsafe_op_in_unsafe_fn = "deny"` stops the build on the generated code, and the generated items raise about 500
  more warnings (`missing_docs`, `missing_debug_implementations`, `use_self`). `rayforce-sys` keeps its existing
  `allow(clippy::all)` and is out of scope for the [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release) docs rule.
- The lint table, as settled (decision). Levels are `warn`, and CI's `-D warnings` makes them a gate, so a local run
  shows warnings and CI fails on them:

  ```toml
  [lints.rust]
  unsafe_op_in_unsafe_fn = "deny"
  missing_docs = "warn"
  missing_debug_implementations = "warn"
  unreachable_pub = "warn"

  [lints.clippy]
  pedantic = { level = "warn", priority = -1 }
  use_self = "warn"
  redundant_clone = "warn"
  undocumented_unsafe_blocks = "warn"
  multiple_unsafe_ops_per_block = "warn"
  unwrap_used = "warn"
  expect_used = "warn"
  panic = "warn"
  clone_on_ref_ptr = "warn"
  missing_errors_doc = "warn"
  missing_panics_doc = "warn"
  must_use_candidate = "warn"
  ```

- The clippy configuration file allows `unwrap`, `expect` and indexing in tests, sets the long-function threshold to
  70 lines, and sets `avoid-breaking-exported-api = false` for the length of the 2.0 work. [S12](12-docs-audit-release.md) (Documentation audit
  and 2.0 release) sets it back to `true`.
- Which warnings get fixed here, and which get an allowance. The rule is fixed so two implementers land in the same
  place:
  - A panic on purpose stays, behind `#[expect(clippy::panic, reason = "...")]` that names the rule. That covers the
    "not on the scope thread" panics and the panics on allocation failure in the vector, list, dict and scalar
    constructors.
  - The clippy configuration's test allowances cover only `#[test]` functions and `#[cfg(test)]` modules. Examples,
    benches and the shared test support code therefore get a file-level allow for `unwrap_used` and `expect_used`,
    with a reason.
  - A warning whose fix changes a public signature, or which [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release) answers with
    documentation (`missing_docs`, `missing_errors_doc`, `missing_panics_doc`, `must_use_candidate`, and pedantic
    lints such as `needless_pass_by_value` on a public function), gets a crate-level allow with a `reason` naming [S12](12-docs-audit-release.md).
    The specs after this one rewrite most of the items those fire on. [S12](12-docs-audit-release.md) removes every one of these allowances.
  - Every other warning is fixed in place.
- Every `unsafe` block gets a `SAFETY:` comment naming the invariant: who owns the pointer, why it is live, why the
  length is in bounds. Blocks holding more than one unsafe operation are split.
- `Debug` goes on every public type that lacks it, which `missing_debug_implementations` forces. For a handle it
  prints what the handle refers to, never a raw pointer. The final `Debug` formats of a few types are owned elsewhere:
  `Value`'s by [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), and the connection handles' and the redacted connect options' by [S11](11-ipc-and-q-connections.md)
  (IPC and q connections).

## Testing Decisions

- A good test here is the compiler. The docs-site blocks are the tests, and they pass when they compile, run or fail
  to compile as their attribute says.
- The coverage test fails on a page with Rust that the doctest run does not include, on an include that names no page,
  and on a page whose Rust block count differs from the number of doctests rustdoc ran for it.
- `make docs-build` fails when an info string leaks into the rendered page or a hidden line shows.
- `make ci` runs the doctests, the lint table and the clippy configuration, with and without default features, so the
  local check matches CI.
- Prior art: the `no_run` and `compile_fail` doctests already in the crate's runtime, value, IPC, poll and q modules.
  The docs blocks follow the same conventions.

## Out of Scope

- Rewriting docs examples for the 2.0 API. Each later spec updates the examples its own change breaks.
- The docs site's theme and navigation, beyond the hook that strips hidden lines.
- Lints or docs for the generated bindings crate.
- Moving to edition 2024. It needs the minimum Rust raised to 1.85, which the [rust-version checklist](rust-version-checklist.md) records.
- Writing the missing doc comments. [S12](12-docs-audit-release.md) (Documentation audit and 2.0 release) does that across the final API.

## Further Notes

- Depends on: nothing. The bug fixes [B1](bugs/b1-refcount-guard.md) (#25, reference count guard), [B2](bugs/b2-lossless-string-element.md) (lossless string element read), [B3](bugs/b3-dict-bad-input.md)
  (`Value::dict` reports bad input) and [B4](bugs/b4-typed-null.md) (`Value::typed_null` panics for every type) land first by ordering, not by
  necessity.
- Blocks: [S05](05-error-type.md) (Error type), [S06](06-runtime-bound-entry-points.md) (Runtime-bound entry points), [S07](07-value-kinds-and-conversions.md) (Value kinds and conversions), [S08](08-element-values-nulls-text-time.md) (Element values:
  nulls, text, time), [S09](09-plain-data-expressions.md) (Plain-data expressions), [S10](10-lambda.md) (Lambda), [S11](11-ipc-and-q-connections.md) (IPC and q connections), [S12](12-docs-audit-release.md) (Documentation
  audit and 2.0 release). Each of them relies on the docs examples compiling.

### Delivery

Three pull requests, each with its own seam:

1. **S04a, docs-site doctests.** The includes, the admonition reshaping, the info-string form, the MkDocs hook, the
   feature gating, the coverage test, the `within` fix and the `PLAN.md` line. Seam: the doctest run and the coverage
   test.
2. **S04b, lint table.** The table, the clippy configuration, the allowances named above, the in-place warning fixes
   and the missing `Debug` impls. It allows `undocumented_unsafe_blocks` and `multiple_unsafe_ops_per_block` at crate
   level with a reason naming S04c. Seam: `make check`.
3. **S04c, unsafe hygiene.** A `SAFETY:` comment on every unsafe block and one unsafe operation per block. It removes
   the two allowances S04b added. Seam: `make check` with both lints on.
