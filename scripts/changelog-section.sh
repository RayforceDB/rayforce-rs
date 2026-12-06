#!/usr/bin/env bash
# Print one version's section of CHANGELOG.md, heading included, and fail when
# there is none. The release workflow runs it before publishing, so a release
# without notes stops there, and again for the GitHub Release and the Zulip
# announcement, so all three read the same text.
#
# A heading is `## X.Y.Z`, optionally followed by a date: `## X.Y.Z — 2026-12-06`.
set -euo pipefail

version="${1:?usage: $0 VERSION}"
root="$(cd "$(dirname "$0")/.." && pwd)"

awk -v version="$version" '
  BEGIN { gsub(/\./, "\\.", version) }
  collecting && /^## / { exit }
  $0 ~ "^## " version "([^0-9A-Za-z.-].*)?$" { collecting = 1; found = 1 }
  collecting { print }
  END { if (!found) exit 1 }
' "$root/CHANGELOG.md" || {
  echo "CHANGELOG.md has no '## $version' section" >&2
  exit 1
}
