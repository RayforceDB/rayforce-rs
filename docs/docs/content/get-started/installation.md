# :octicons-package-16: Installation

The RayforceDB core is C, and it ships inside the `rayforce-sys` crate as a
pinned git submodule. The build script compiles it into a static library
(`librayforce.a`) and links it statically — so there is nothing to fetch while
building, and nothing to install at runtime.

## :material-clipboard-check-outline: Prerequisites

- **Linux or macOS.** The crate does not compile for other targets: its
  soundness rests on an order of thread-local destruction that only these two
  are known to keep.
- A recent **Rust** toolchain: edition 2021, and at least the `rust-version` the
  crate declares, which its crates.io page shows. Install via
  [rustup](https://rustup.rs).
- A **C toolchain** — `make` and `clang` — to build the RayforceDB core.
- **`libclang`**, required by [`bindgen`](https://github.com/rust-lang/rust-bindgen)
  to generate the raw FFI bindings.

/// note | Where `bindgen` finds `libclang`
On macOS, with Xcode or the Command Line Tools installed
(`xcode-select --install`), nothing needs setting: `bindgen` finds their
`libclang` on its own. On Debian and Ubuntu, install `clang` and
`libclang-dev`.

`LIBCLANG_PATH`, the directory holding the `libclang` to load, is an
override only: set it when `bindgen` finds no `libclang`, or to choose a
different one. On Debian and Ubuntu, point it at the LLVM of clang's major
version, the first field of what `clang -dumpversion` prints:

```sh
export LIBCLANG_PATH=/usr/lib/llvm-$(clang -dumpversion | cut -d. -f1)/lib
```
///

/// note | The core is built for the building machine's CPU
The core compiles with `-march=native`, so a binary built on one machine can
die with `SIGILL` on another whose CPU lacks some of its instructions. To
build for a baseline instead, set `RAY_MARCH` to a `-march` value before
building: `x86-64-v3` (AVX2) on x86-64, `armv8.2-a` on 64-bit ARM. Empty
means unset. A change rebuilds the core, in a
[checkout of your own](#building-against-your-own-core-checkout) too.

```sh
export RAY_MARCH=x86-64-v3   # or armv8.2-a on 64-bit ARM
```
///

## :material-tag-outline: Which core version gets linked

Each release of `rayforce` links one specific core version. It is pinned in two
places that must agree:

| What | Where |
| --- | --- |
| The core sources | the `rayforce-sys/vendor/rayforce` submodule |
| The version stamped into the library | `CORE_VERSION` / `CORE_COMMIT` in `rayforce-sys/build.rs` |

The constants exist because the core's `Makefile` normally takes its version
from the newest `vX.Y.Z` tag of its repository, and a crate unpacked from
crates.io has no git history to read. `scripts/check-vendored-pin.sh` asserts
the two agree, and CI runs it on every push.

As a consumer you get the core that matches the `rayforce` version you depend
on — pick a different core by picking a different `rayforce` release. The two
sections below are for changing that pin yourself.

### :material-source-branch: Building against your own core checkout

To develop against a core you are changing, point `RAYFORCE_SRC` at it. It takes
precedence over the vendored copy, and is built in place so your incremental
state and the version its git history reports are preserved. `RAYFORCE_Q_SRC`
does the same for the `rayforce-q` IPC client.

/// warning | Switching core flavour or `RAY_MARCH` rebuilds your checkout from scratch

The one exception to "incremental state is preserved". Release and debug
objects share every filename, as do objects built for different CPUs, and `make`
tracks headers but not flags, so flipping `RAYFORCE_CORE_DEBUG` or setting
or changing [`RAY_MARCH`](#prerequisites) would otherwise archive a mixed
library. The build script therefore drops every object under `src/` and
the `librayforce.a` beside them on the first build after a change, and
records the flags in an untracked `.stamp` file next to them. Nothing
tracked by git is touched.
///

```sh
export RAYFORCE_SRC=/path/to/rayforce
export RAYFORCE_Q_SRC=/path/to/rayforce-q

cargo build
cargo test
```

Unset them to go back to the vendored sources.

### :material-arrow-up-bold-box-outline: Bumping the pinned version

Moving the pin means moving the submodule and the constants together:

```sh
# 1. Move the submodule to the new tag.
git -C rayforce-sys/vendor/rayforce fetch --tags
git -C rayforce-sys/vendor/rayforce checkout v3.5.0
git add rayforce-sys/vendor/rayforce

# 2. Read back the values build.rs must stamp.
git -C rayforce-sys/vendor/rayforce describe --tags --exact-match   # -> v3.5.0
git -C rayforce-sys/vendor/rayforce rev-parse --short=7 HEAD        # -> e.g. 1a2b3c4
```

Then edit `rayforce-sys/build.rs` to match — `CORE_VERSION` is the tag without
its leading `v`:

```rust
# use rayforce::expr::{
#     avg, col, count, distinct, first, last, lit, max, med, min, sum, Expr, Operation,
# };
# use rayforce::types::{Guid, Str, Table};
# use rayforce::{Runtime, Value};
# Runtime::scope(|rt| {
const CORE_VERSION: &str = "3.5.0";
const CORE_COMMIT: &str = "1a2b3c4";
# Ok(())
# }).unwrap();
```

And check the result:

```sh
./scripts/check-vendored-pin.sh   # fails, with the mismatch named, if they disagree
cargo test --workspace
```

Between releases the pin can be a commit of the core's `dev` branch instead of
a tag. `CORE_COMMIT` is that commit, and `CORE_VERSION` the newest release it
contains, which is what the core's own `Makefile` stamps on it. Release tags
sit on `master`, so a release counts as contained when its commit is an
ancestor of the pin, or when the release commit's parent with the same tree is:
a `dev` → `master` merge before the core merges it back. The check fails when
the pin contains no release under `CORE_VERSION`, or contains a newer one.

The same applies to `rayforce-sys/vendor/rayforce-q`, minus the constants —
nothing is stamped from it, so moving the submodule is the whole change.

!!! warning "A new core may need the bindgen allowlist updated"
    A few of the symbols the safe crate calls are not in the public
    `rayforce.h` — they are read from the core's private headers instead,
    into `rayforce_sys::unstable`.
    `CORE_PRIVATE_HEADERS` and `INTERNAL_FNS` in `rayforce-sys/build.rs` name
    those headers and symbols. Signatures need no maintenance, since bindgen
    reads them from the core, but a bump that renames or relocates one will
    fail the build: bindgen emits nothing for it and the safe crate stops
    compiling against `rayforce_sys`. Fix it by updating those two lists.

!!! note "Tests run single-threaded"
    The engine runs on a single thread with one live runtime per process, so the
    test suite is serialized. Run it with `RUST_TEST_THREADS=1` (or via the
    crate's `serial_test` setup) if you invoke tests directly.

## :material-package-variant-closed: Adding the dependency

Add `rayforce` to your crate:

```sh
cargo add rayforce@2.0.0-beta.1
```

or in `Cargo.toml`:

```toml
[dependencies]
rayforce = "2.0.0-beta.1"
```

The 2.0 line is in beta. Cargo picks a pre-release only for a requirement that
names one, so `"2"` finds no version until 2.0.0 is out, and `cargo add
rayforce` alone adds 1.x. `"2.0.0-beta.1"` also takes a later beta and 2.0.0
itself.

### Time and its features

No feature is on by default. With none, a `Timestamp` converts to and from
std's `SystemTime`, and a `Timespan` to and from `std::time::Duration`. Each
feature below adds the conversions of one time library, and you turn on the
one your code uses.

### The `jiff` feature

The `jiff` feature is off by default. It adds conversions between the
RayforceDB temporal types and [`jiff`](https://docs.rs/jiff) types:
`civil::Date` and `Date`, `civil::Time` and `Time`, `jiff::Timestamp` and
`Timestamp`, `SignedDuration` and `Timespan` (the RayforceDB epoch is
`2000-01-01`). It builds jiff without its time zone database.

To turn it on:

```toml
[dependencies]
rayforce = { version = "2.0.0-beta.1", features = ["jiff"] }
```

### The `chrono` feature

The `chrono` feature is off by default. It adds conversions between the
RayforceDB temporal types and [`chrono`](https://docs.rs/chrono) types:
`NaiveDate` and `Date`, `NaiveTime` and `Time`, `DateTime<Utc>` and
`Timestamp`, `chrono::Duration` and `Timespan` (the RayforceDB epoch is
`2000-01-01`).

To turn it on:

```toml
[dependencies]
rayforce = { version = "2.0.0-beta.1", features = ["chrono"] }
```

### The `serde` feature

The `serde` feature is off by default. It adds
`rayforce::serde::from_table`, which reads every row of a table into a type
of yours that derives serde's `Deserialize`; [Read into
Structs](../documentation/table/read-into-structs.md) shows it. The derive
comes from serde's own `derive` feature.

To turn it on:

```toml
[dependencies]
rayforce = { version = "2.0.0-beta.1", features = ["serde"] }
serde = { version = "1", features = ["derive"] }
```

## :material-arrow-right: Next steps

- [:material-human-greeting-variant: Overview](overview.md) — the 30-second
  quickstart.
- [:material-cog-outline: Technical Details](technical-details.md) — how the
  workspace and runtime are put together.
