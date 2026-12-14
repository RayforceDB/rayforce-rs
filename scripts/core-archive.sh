#!/usr/bin/env bash
# Build the tests, check the core archive they link (librayforce.a) is the
# flavour that was asked for, and print the directory that holds it.
# `make fuzz` runs it alone; core-server.sh runs it before building the server
# into the same directory.
#
# The flavour is RAYFORCE_CORE_DEBUG, as rayforce-sys/build.rs reads it.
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
