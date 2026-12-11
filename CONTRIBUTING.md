# Contributing to rayforce-rs

Thank you for helping. This page says how to build and test the bindings, what a pull
request needs before it merges, and how a release is made. Questions are welcome on the
[RayforceDB Zulip](https://rayforcedb.zulipchat.com); a vulnerability or a soundness hole
goes through [SECURITY.md](SECURITY.md), not a public issue.

## Setup

You need a C toolchain (`make`, `clang`), `libclang` for `bindgen`,
[rustup](https://rustup.rs), the Python that `docs/.python-version` names, with its
`venv` module, for the docs site `make ci` builds, and for its test of the release scripts
the tools the header of `scripts/test-release.sh` lists, such as `perl` and `ruby`. In
this repository rustup picks the compiler that
`rust-toolchain.toml` names, so you install no Rust by hand; the crates themselves build
with the Rust that `rust-version` in `Cargo.toml` names, or later. The C core and the
rayforce-q client are git submodules under `rayforce-sys/vendor/`:

```sh
git clone --recurse-submodules https://github.com/RayforceDB/rayforce-rs
# in an existing clone:
git submodule update --init --recursive
# then the cargo tools the gates run, at their pinned versions (`make setup` does both):
make tools
```

`make tools` compiles each tool the Makefile pins, which takes a few minutes. With
[cargo-binstall](https://github.com/cargo-bins/cargo-binstall) installed,
`make tools CARGO_INSTALL='cargo binstall --no-confirm --locked'` downloads prebuilt
binaries of the same versions instead, as CI does.

The [README](README.md#working-on-the-bindings) covers pointing the build at your own
checkout of the core (`RAYFORCE_SRC`), choosing the CPU it is compiled for (`RAY_MARCH`),
and moving the pinned core version.

## Branches

Pull requests go to `dev`, the default branch. `master` holds releases only: the one
pull request it takes is `dev` → `master`, and merging it publishes a version.

## Before you open a pull request

The Makefile is the one entry point; `make` alone lists its targets. CI runs the same
ones, and a pull request merges only when they pass. `make ci` runs every target CI
requires in one go, so it is the gate to pass before you push; `make check` and
`make test` are the shorter loops while you work:

```sh
make ci       # the gate: every target CI requires of a pull request
make check    # rustfmt, clippy and rustdoc, warnings denied
make test     # the whole suite, against a real server
```

Worth knowing about the tests:

- **They run on one thread.** The runtime is a process-wide singleton, so the Makefile
  and `.cargo/config.toml` set `RUST_TEST_THREADS=1`. Do not override it.
- **The IPC tests need a server binary.** `rayforce/tests/it/ipc/` and the q tests start a
  real `rayforce` process. `make test` builds it from the vendored core and fails if a
  test cannot find it. A bare `cargo test` has no binary, and those tests then return
  early and report as passed.
- **The suite runs against a release and a debug build of the core**, in CI and in
  `make ci`. The debug build arms the core's detector for a stale retain or release, the
  bug class a binding is most likely to introduce. `make test CORE=debug` runs that leg
  alone, the quick check when you touch ownership: `Value`, `raw.rs`, anything that
  calls `ray_retain` or `ray_release`.
- **A property test shuffles the runtime's lifecycle.** `rayforce/tests/lifecycle_fuzz.rs`
  runs random orderings of scopes, caches, close hooks, connections, panics and threads,
  each case in a child process, a few hundred of them in `make test`. The weekly run takes
  the many more that `CASES` in the Makefile sets, with `make fuzz CORE=debug`. A failure
  prints its shrunk case; save it as a plain test in
  `rayforce/tests/it/runtime/lifecycle.rs`.

`make coverage` prints how much of the crate the tests run, `make semver` compares the
public API with the newest release (CI reports it on a pull request without blocking),
`make docs` serves the documentation site locally, and `make docs-build` builds it with
`--strict`, as CI does on every pull request. Both run mkdocs from `docs/.venv`, a
virtualenv that `scripts/docs-venv.sh` makes from `docs/requirements.txt`; the script's
header says when it makes it again.

### The docs site's examples

Every Rust block under `docs/docs/` is a doctest: `rayforce/src/docs_site.rs`
includes each page that has one, and `make test` compiles and runs them. A new page
with Rust on it gets a `page!` line there, and `rayforce/tests/docs_site.rs` fails
until it has one, or when a page has a block rustdoc did not see.

- Setup a reader does not need goes on rustdoc's hidden `# ` lines; the site drops them.
- Attributes follow a space, not a comma: `rust no_run` for a block that needs a
  server or a file, `rust compile_fail` for one that shows a mistake.
- A box holding a Rust block or a second paragraph is written `/// note | Title`
  ... `///`. rustdoc cannot see a fence indented under a `!!!` box.

### One place per pin

Every tool version is written once: in the tool's own file if it reads one
(`rust-toolchain.toml`, `docs/requirements.txt`), otherwise in the Pins block at the
top of the [Makefile](Makefile), which lists where each pin lives. CI reads versions
from there and never carries its own copy: a cargo tool's comes from
`make -s tool-spec TOOL=<name>`. A CI step that does real work calls a `make` target
rather than spelling the command out; setup steps (checkout, caches, toolchain and
tool installs) stay inline. A new tool gets its pin the same way.

## What a pull request needs

- **One purpose.** A fix, a feature, or a core bump, not several. Small pull requests are
  reviewed sooner.
- **A test** for a change in behaviour. A bug fix comes with the test that fails without it.
- **A changelog entry** under `## Unreleased` in [`CHANGELOG.md`](CHANGELOG.md), in the
  `Added`, `Changed` or `Fixed` group. Add the heading back at the top if a release
  has just taken it. Follow the entries already there: a bold first
  sentence that says what changed for the user, then what it was before, what it is now,
  and the issue number. Say plainly when a change breaks existing code. A pull request
  that changes nothing a user can see (CI, docs, repository upkeep) gets the
  `skip-changelog` label instead; ask a maintainer to add it.
- **Commit messages** in the style of the history: `type(scope): summary`, with the types
  `feat`, `fix`, `docs`, `test`, `build`, `ci`, `refactor`. The summary says what was
  wrong and what the commit does about it. This is a convention, not a check.

## Review and merge

Every pull request needs an approval from a [code owner](.github/CODEOWNERS) and green CI.
A new push drops earlier approvals, and review threads are resolved before the merge.
Pull requests are squash-merged, so the pull request's title becomes the commit on
`dev`: write it as you would a commit message. Nobody pushes to `dev` or `master` directly.

## Releases

Maintainers release, with two pull requests:

```sh
make release VERSION=X.Y.Z   # opens "release: X.Y.Z" into dev
make ship                    # after it is merged: opens the dev -> master pull request "X.Y.Z"
```

A pre-release does not deploy the docs site, so a guide that names a pre-release first
goes live with the next stable release. Before you run `make release` for it, set each
install line under `docs/` on `dev` to the release's major version, which is `"2"` for
2.0.0, or to a plain `cargo add rayforce`, and drop the pre-release paragraph. Until then,
`make release` refuses a stable version and prints each line in `docs/` that names a
pre-release. The `dev` → `master` pull request's check does the same, since a pull
request merged into `dev` after `make release` can name a pre-release again.

`make release` bumps the version in `Cargo.toml` and `Cargo.lock` and turns the
changelog's `## Unreleased` heading into `## X.Y.Z - <date>`. CI checks the `dev` →
`master` pull request's title, the version and the changelog section. For a stable
version, it checks the guide too. Merge the pull request with a **merge commit**,
never a squash. The merge commit's second parent is `dev`'s head, so the next release
shows only what is new. A squash would leave `master` with a commit `dev` does not have,
and the next release would show conflicts that are not real.

The merge starts `.github/workflows/release.yml`, which runs the whole of CI again,
publishes `rayforce-sys` and `rayforce` to crates.io, and creates the tag and the GitHub
Release from the changelog section. Nobody pushes a tag. A published version cannot be
replaced, and a tag is never moved.

Versions follow [Semantic Versioning](https://semver.org). Both crates share one version.

## Conduct

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
