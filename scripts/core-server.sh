#!/usr/bin/env bash
# Build the core's server binary beside the librayforce.a the tests link, check
# the archive is the flavour that was asked for, and print the directory that
# holds both. `make test` and `make coverage` run it and point RAYFORCE_BINARY
# at <dir>/rayforce, so the IPC tests run instead of returning early.
#
# tests/ipc.rs spawns a real server to exercise TcpClient, the path Runtime's
# poll teardown lives on. Without a binary those tests report as passed.
#
# The flavour is RAYFORCE_CORE_DEBUG, as rayforce-sys/build.rs reads it. Only
# the archive follows it: build.rs passes its debug flags to its own `make lib`
# alone, so the server is built at release flags either way.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

# `cargo build` runs build.rs, which stages the vendored core into OUT_DIR and
# runs `make lib` there. Cargo names that OUT_DIR in its build-script-executed
# message, fresh build or not; globbing target/ for it instead broke when cargo
# 1.100 moved build/<pkg>-<hash>/out to build/<pkg>/<hash>/out, a layout cargo
# documents as its own implementation detail. The JSON goes to a file, not a
# pipe, so a failed build still fails the script.
log="$(mktemp)"
trap 'rm -f "$log"' EXIT
cargo build --workspace --tests --locked --message-format=json-render-diagnostics > "$log"
out="$(jq -r 'select(.reason == "build-script-executed" and (.package_id | contains("rayforce-sys"))) | .out_dir' "$log" | tail -1)"
# Absolute, as cargo reports it: cargo runs each test binary with the cwd set to
# its own crate root, so a workspace-relative RAYFORCE_BINARY would not resolve.
core="$out/core"
if [ -z "$out" ] || [ ! -f "$core/librayforce.a" ]; then
  echo "cargo reported no rayforce-sys OUT_DIR holding core/librayforce.a" >&2
  exit 1
fi

# `make release` in the staged tree. It and build.rs's `make lib` build disjoint
# objects (*.rel.o and *.lib.o), so this is a second engine build. The three
# make variables are read back out of build.rs rather than restated, the way
# check-vendored-pin.sh reads them: the vendored build drops -Werror on purpose,
# and `git` resolving RAY_VERSION from inside OUT_DIR would stamp this
# repository's HEAD into the server binary instead of the core's.
#
# An empty RAY_MARCH means unset, as it does to build.rs: the core's Makefile
# would otherwise take it from the environment and pass a bare `-march=`.
[ -n "${RAY_MARCH:-}" ] || unset RAY_MARCH
field() { sed -n "s/^const $1: &str = \"\(.*\)\";\$/\1/p" rayforce-sys/build.rs; }
make -C "$core" -j"$(getconf _NPROCESSORS_ONLN)" release \
  WARNS="$(field CORE_WARNS)" \
  RAY_VERSION="$(field CORE_VERSION)" \
  GIT_HASH="$(field CORE_COMMIT)" >&2

# The debug flavour's whole purpose is that -DDEBUG reached the archive, arming
# the core's stale retain/release detector (DFD). A break in the
# RAYFORCE_CORE_DEBUG plumbing would turn a debug run into a second release run
# that stays green forever, so both flavours assert, in opposite directions:
# without the release control, a grep that matched nothing anywhere would pass.
# This proves the detector is compiled in, not that it is armed; arming is
# RAY_DFD at run time.
#
# `grep -c`, not `grep -q`: `-q` exits on the first match, `nm` then takes
# SIGPIPE, and under `pipefail` the pipeline reports failure, so a present
# symbol would read as absent.
n="$(nm "$core/librayforce.a" 2>/dev/null | grep -c ray_dfd_check_live || true)"
case "${RAYFORCE_CORE_DEBUG:-}" in
  ""|0)
    if [ "$n" -ne 0 ]; then
      echo "release archive carries ray_dfd_check_live ($n): this built the debug flavour" >&2
      exit 1
    fi ;;
  *)
    if [ "$n" -eq 0 ]; then
      echo "debug archive carries no ray_dfd_check_live: DFD did not compile in, so this run detects nothing" >&2
      exit 1
    fi ;;
esac
echo "core at $core: ${n} ray_dfd_check_live symbols, as expected" >&2

echo "$core"
