# Contributing to rayforce-rs

Thank you for helping. This page says how to build and test the bindings, what a pull
request needs before it merges, and how a release is made. Questions are welcome on the
[RayforceDB Zulip](https://rayforcedb.zulipchat.com); a vulnerability or a soundness hole
goes through [SECURITY.md](SECURITY.md), not a public issue.

## Setup

You need a C toolchain (`make`, `clang`), `libclang` for `bindgen`, and Rust 1.74 or later.
The C core and the rayforce-q client are git submodules under `rayforce-sys/vendor/`:

```sh
git clone --recurse-submodules https://github.com/RayforceDB/rayforce-rs
# in an existing clone:
git submodule update --init --recursive
```

The [README](README.md#working-on-the-bindings) covers pointing the build at your own
checkout of the core (`RAYFORCE_SRC`), choosing the CPU it is compiled for (`RAY_MARCH`),
and moving the pinned core version.

## Before you open a pull request

CI runs these, and a pull request merges only when they pass:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Three things about the tests are easy to miss:

- **They run on one thread.** The runtime is a process-wide singleton, so
  `.cargo/config.toml` sets `RUST_TEST_THREADS=1`. Do not override it.
- **The IPC tests need a server binary.** `rayforce/tests/ipc.rs` and the q tests start a
  real `rayforce` process, found through `RAYFORCE_BINARY`. Without one they return early
  and report as passed. CI builds the binary and sets `RAYFORCE_REQUIRE_SERVER=1`, which
  turns a missing binary into a failure, so a change to IPC code should be run that way
  locally too.
- **CI runs the suite twice**, against a release and a debug build of the core. The debug
  build (`RAYFORCE_CORE_DEBUG=1 RAY_DFD=1`) arms the core's detector for a stale retain or
  release, the bug class a binding is most likely to introduce. Run it when you touch
  ownership: `Value`, `raw.rs`, anything that calls `ray_retain` or `ray_release`.

## What a pull request needs

- **One purpose.** A fix, a feature, or a core bump, not several. Small pull requests are
  reviewed sooner.
- **A test** for a change in behaviour. A bug fix comes with the test that fails without it.
- **A changelog entry** under `## Unreleased` in `docs/docs/content/CHANGELOG.md`, in the
  `Added`, `Changed` or `Fixed` group. Follow the entries already there: a bold first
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
`master`: write it as you would a commit message. Nobody pushes to `master` directly.

## Releases

Maintainers release. The version in the root `Cargo.toml` is bumped and the changelog's
`## Unreleased` heading becomes the version, in a pull request titled `release: X.Y.Z`.
Once it is merged, a tag `X.Y.Z` on that commit starts `.github/workflows/release.yml`,
which runs the whole of CI again and then publishes `rayforce-sys` and `rayforce` to
crates.io. A published version cannot be replaced, and a tag is never moved.

Versions follow [Semantic Versioning](https://semver.org). Both crates share one version.

## Conduct

Everyone taking part follows the [Code of Conduct](CODE_OF_CONDUCT.md).
