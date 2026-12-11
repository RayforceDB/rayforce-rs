#!/usr/bin/env bash
# Fail when <version> is not a release version, or when it deploys the docs
# site and the site at <ref> names a pre-release, printing each line that
# does. .github/workflows/docs.yml deploys the site only for a version without
# a `-`. So the guide first goes live with the next stable release. By then it
# must name no pre-release.
#
# scripts/release-pr.sh runs it on origin/dev before it opens the release pull
# request. .github/workflows/release-pr.yml runs it again, through `make
# check-guide`, on the head of the dev -> master pull request, to catch what
# `make release` misses. A pull request merged into dev after `make release` can
# bring such a line back. A release pull request opened by hand never runs
# `make release`.
#
# usage: MKDOCS_YML=<file> check-guide.sh <version> <ref>, as make check-guide
#        and make release run it with the Makefile's MKDOCS_YML
#        check-guide.sh --grammar   print the ERE a whole release version matches
set -euo pipefail

# A release is X.Y.Z or a pre-release of it. The check looks for any
# pre-release of these kinds, numbered or not, so a kind added here reaches it
# too.
stable='[0-9]+\.[0-9]+\.[0-9]+'
pre_release="$stable-(alpha|beta|rc)"
grammar="^($stable|$pre_release\.[0-9]+)\$"

usage() {
  printf 'usage: %s <version> <ref>\n   or: %s --grammar\n' "$0" "$0" >&2
  exit 2
}
if [ $# -eq 1 ] && [ "$1" = --grammar ]; then
  printf '%s\n' "$grammar"
  exit 0
fi
[ $# -eq 2 ] || usage
case "$2" in '' | -*) usage ;; esac
version="$1"
ref="$2"

# release-pr.yml reads the version from Cargo.toml and holds it to no grammar
# but this one, so a version outside it is refused before the skip below lets
# it through. [[ =~ ]] matches the whole string; grep would match a line of it.
if ! [[ $version =~ $grammar ]]; then
  printf '%s is not a release version; it must match %s\n' "'$version'" "$grammar" >&2
  usage
fi

# The step "Read whether the version is a pre-release" in
# .github/workflows/docs.yml tells which versions deploy the site. docs.yml
# does not deploy it for a version with a `-`, so no guide goes live to check.
# Change this skip with that step.
case "$version" in
  *-*) exit 0 ;;
esac

cd "$(dirname "$0")/.."
die() { echo "$1" >&2; exit 1; }

# mkdocs builds the pages from docs/docs, since mkdocs.yml sets no docs_dir,
# and theme overrides from docs/overrides. The check reads the whole folder
# that holds mkdocs.yml, the file the Makefile's MKDOCS_YML names and passes to
# mkdocs with -f, so it covers both, and a page moved anywhere inside it. It
# refuses when <ref> lacks mkdocs.yml, since git grep reads a missing folder as
# no match, and a site moved out of docs/ can leave files such as
# rust-version-checklist.md behind.
# The changelog page holds a heading and a `--8<--` include of the root
# CHANGELOG.md, so the grep never sees the versions CHANGELOG.md lists.
# README.md stays out, as its docs.rs links name a caret requirement a stable
# release satisfies. Without --no-pager, git pages matches bound for a
# terminal, so make release can stop at the pager's prompt, and less may wipe
# the lines on exit.
mkdocs_yml="${MKDOCS_YML:?run it through make: make release, or make check-guide}"
guide="$(dirname "$mkdocs_yml")"
git rev-parse -q --verify "$ref^{commit}" >/dev/null || die "$ref names no commit"
git cat-file -e "$ref:$mkdocs_yml" 2>/dev/null ||
  die "$ref has no $mkdocs_yml; set MKDOCS_YML in the Makefile to the file mkdocs builds"
if git --no-pager grep -I -nE "$pre_release" "$ref" -- "$guide" >&2; then
  die "$guide/ names a pre-release in the lines above, and $version is the release that deploys it; on dev, set each line to \"${version%%.*}\" or \`cargo add rayforce\`, and drop the pre-release paragraph"
fi
