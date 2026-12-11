#!/usr/bin/env bash
# Fail when the docs site at <ref> names a pre-release, printing each line that
# does. .github/workflows/docs.yml deploys the site only for a version without
# a `-`, so the guide first goes live with the next stable release and must not
# name a pre-release by then.
#
# scripts/release-pr.sh runs it on origin/dev for a stable VERSION, and
# .github/workflows/release-pr.yml on the dev -> master pull request's head for
# a stable version: a pull request merged into dev after `make release` can
# bring such a line back, and a release pull request opened by hand skips
# `make release`.
#
# usage: check-guide.sh <ref>
#        check-guide.sh --grammar   print the ERE a whole release version matches
set -euo pipefail

# A release is X.Y.Z or a pre-release of it. The check looks for the same
# pre-releases, so a kind added here reaches it too.
stable='[0-9]+\.[0-9]+\.[0-9]+'
pre_release="$stable-(alpha|beta|rc)\.[0-9]+"

case "${1:-}" in
  --grammar)
    printf '%s\n' "^($stable|$pre_release)\$"
    exit 0
    ;;
  '' | -*)
    echo "usage: $0 <ref>   (or --grammar)" >&2
    exit 2
    ;;
esac
ref="$1"

cd "$(dirname "$0")/.."
die() { echo "$1" >&2; exit 1; }

# mkdocs builds the pages from docs/docs, since mkdocs.yml sets no docs_dir,
# and theme overrides from docs/overrides. The check reads the whole folder
# that holds mkdocs.yml, the file the Makefile passes to mkdocs with -f, so it
# covers both, and a page moved anywhere inside it. It refuses when <ref> lacks
# mkdocs.yml, since git grep reads a missing folder as no match, and a site
# moved out of docs/ can leave files such as rust-version-checklist.md behind.
# The changelog page holds a heading and a `--8<--` include of the root
# CHANGELOG.md, so the grep never sees the versions CHANGELOG.md lists.
# README.md stays out, as its docs.rs links name a caret requirement a stable
# release satisfies. Without --no-pager, git pages matches bound for a
# terminal, so make release can stop at the pager's prompt, and less may wipe
# the lines on exit.
mkdocs_yml=docs/mkdocs.yml
guide="$(dirname "$mkdocs_yml")"
git rev-parse -q --verify "$ref^{commit}" >/dev/null || die "$ref names no commit"
git cat-file -e "$ref:$mkdocs_yml" 2>/dev/null ||
  die "$ref has no $mkdocs_yml; set mkdocs_yml= in scripts/check-guide.sh to the file the Makefile passes to mkdocs with -f"
if git --no-pager grep -I -nE "$pre_release" "$ref" -- "$guide" >&2; then
  die "$guide/ names a pre-release in the lines above, and a stable release deploys it; on dev, set each line to the release's major version, \"2\" for 2.0.0, or to \`cargo add rayforce\`, and drop the pre-release paragraph"
fi
