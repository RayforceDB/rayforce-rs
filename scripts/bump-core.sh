#!/usr/bin/env bash
# Move the vendored core to REF and the constants in rayforce-sys/build.rs with
# it. The pin lives in both places and they must agree; see "Choosing the core
# version" in the README.
#
#   bump-core.sh v3.6.0            a release: CORE_VERSION is read off the tag
#   bump-core.sh 38fd4be 3.5.0     a dev commit: name the newest release it contains
set -euo pipefail

ref="${1:-}"
version="${2:-}"
if [ -z "$ref" ]; then
  echo "usage: make bump-core REF=v3.6.0   or   make bump-core REF=<commit> VERSION=<X.Y.Z>" >&2
  exit 2
fi
if [ -z "$version" ]; then
  case "$ref" in
    v[0-9]*.[0-9]*.[0-9]*) version="${ref#v}" ;;
    *) echo "$ref is not a release tag: pass VERSION, the newest core release that commit contains" >&2; exit 2 ;;
  esac
fi

root="$(cd "$(dirname "$0")/.." && pwd)"
core="$root/rayforce-sys/vendor/rayforce"
build_rs="$root/rayforce-sys/build.rs"

git -C "$core" fetch --quiet --tags origin
git -C "$core" checkout --quiet --detach "$ref"
commit="$(git -C "$core" rev-parse --short=7 HEAD)"

# -i.bak, then remove: the one spelling of in-place sed that GNU and BSD share.
sed -i.bak \
  -e "s/^const CORE_VERSION: &str = \".*\";\$/const CORE_VERSION: \&str = \"$version\";/" \
  -e "s/^const CORE_COMMIT: &str = \".*\";\$/const CORE_COMMIT: \&str = \"$commit\";/" \
  "$build_rs"
rm "$build_rs.bak"

"$root/scripts/check-vendored-pin.sh"
git -C "$root" add rayforce-sys/vendor/rayforce rayforce-sys/build.rs
echo "core is $version ($commit), staged. Next: make test, then a changelog entry saying what the bump changes for users."
