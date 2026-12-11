#!/usr/bin/env bash
# Assert the packaged rayforce-sys crate carries build.rs's own modules and
# every vendored file build.rs reads, and no build artifacts.
#
# A .crate missing a vendored source builds fine here, where the submodules are
# on disk, and then fails for every consumer and on docs.rs, which have no
# network to fetch it. rayforce-sys/Cargo.toml's `include` list decides what
# ships, and it is matched against the filesystem, not git, so a local
# `make lib` could also leak its .o/.d files into the package.
#
# CI and the release workflow both run this. Of the core, build.rs reads the
# Makefile and every .c and .h under include/ and src/ (`stage_core`, which
# mirrors them into OUT_DIR), so that part of the list is the core's tracked
# files rather than a copy that would go stale with each pin; build.rs's own
# modules are the tracked files under build/. Of rayforce-q it reads five
# files, listed by hand: a file build.rs starts reading joins that list,
# beside `include`.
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

core="$root/rayforce-sys/vendor/rayforce"
core_sources="$(git -C "$core" ls-files -- 'include/*.[ch]' 'src/*.[ch]')"
if [ -z "$core_sources" ]; then
  echo "vendored core is missing from $core" >&2
  echo "run: git submodule update --init --recursive" >&2
  exit 1
fi

modules="$(git -C "$root/rayforce-sys" ls-files -- 'build/*.rs')"

required="LICENSE
$modules
vendor/rayforce/Makefile
$(sed 's|^|vendor/rayforce/|' <<<"$core_sources")
vendor/rayforce-q/q.c
vendor/rayforce-q/q.h
vendor/rayforce-q/q_server.c
vendor/rayforce-q/q_server.h
vendor/rayforce-q/embed/rayforce_q.c"

packaged="$(cd "$root" && cargo package -p rayforce-sys --list ${flags[@]+"${flags[@]}"})"

status=0
while IFS= read -r f; do
  if ! grep -qxF "$f" <<<"$packaged"; then
    echo "$f is missing from the packaged rayforce-sys crate" >&2
    status=1
  fi
done <<<"$required"
if grep -qE '\.(o|d)$' <<<"$packaged"; then
  echo "build artifacts leaked into the packaged rayforce-sys crate:" >&2
  grep -E '\.(o|d)$' <<<"$packaged" >&2
  status=1
fi

if [ "$status" -eq 0 ]; then
  echo "packaged crate OK: rayforce-sys carries the $(wc -l <<<"$required" | tr -d ' ') files build.rs needs, $(wc -l <<<"$packaged" | tr -d ' ') files in all"
fi
exit "$status"
