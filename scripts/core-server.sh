#!/usr/bin/env bash
# Build the core's server binary beside the librayforce.a the tests link, and
# print the directory that holds both. core-archive.sh builds and checks the
# archive first. `make test` and `make coverage` run this and point
# RAYFORCE_BINARY at <dir>/rayforce, so the IPC tests run instead of returning
# early.
#
# tests/it/ipc/ spawns a real server to exercise ipc::Connection, the path Runtime's
# poll teardown lives on. Without a binary those tests report as passed.
#
# Only the archive follows the flavour: build.rs passes its debug flags to its
# own `make lib` alone, so the server is built at release flags either way.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
cd "$root"

core="$(./scripts/core-archive.sh)"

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

echo "$core"
