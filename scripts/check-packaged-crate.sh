#!/usr/bin/env bash
# Assert the packaged rayforce-sys crate carries the vendored files its build.rs
# needs, and no build artifacts.
#
# A .crate missing a vendored source builds fine here, where the submodules are
# on disk, and then fails for every consumer and on docs.rs, which have no
# network to fetch it. rayforce-sys/Cargo.toml's `include` list decides what
# ships, and it is matched against the filesystem, not git, so a local
# `make lib` could also leak its .o/.d files into the package.
#
# CI and the release workflow both run this, so `required` below is the one
# list a newly compiled source joins, beside `include`.
#
# Usage: check-packaged-crate.sh [--allow-dirty]
#
#   --allow-dirty  Passed to `cargo package`. CI and a local run take it, to
#                  check a working tree. The release workflow does not, so a
#                  release from a dirty tree fails here, before publishing.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"

flags=()
case "${1-}" in
  "") ;;
  --allow-dirty) flags=(--allow-dirty) ;;
  *)
    echo "usage: $0 [--allow-dirty]" >&2
    exit 2
    ;;
esac

required=(
  vendor/rayforce/include/rayforce.h
  vendor/rayforce/Makefile
  vendor/rayforce-q/q.c
  vendor/rayforce-q/q_server.c
  vendor/rayforce-q/embed/rayforce_q.c
)

packaged="$(cd "$root" && cargo package -p rayforce-sys --list ${flags[@]+"${flags[@]}"})"

status=0
for f in "${required[@]}"; do
  if ! grep -qx "$f" <<<"$packaged"; then
    echo "$f is missing from the packaged rayforce-sys crate" >&2
    status=1
  fi
done
if grep -qE '\.(o|d)$' <<<"$packaged"; then
  echo "build artifacts leaked into the packaged rayforce-sys crate:" >&2
  grep -E '\.(o|d)$' <<<"$packaged" >&2
  status=1
fi

if [ "$status" -eq 0 ]; then
  echo "packaged crate OK: rayforce-sys carries its vendored sources, $(wc -l <<<"$packaged" | tr -d ' ') files"
fi
exit "$status"
