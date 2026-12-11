#!/usr/bin/env bash
# Open the pull request that sets VERSION on dev: a branch off dev's head with
# the version bumped in Cargo.toml and Cargo.lock, and the changelog's
# `## Unreleased` entries moved under `## VERSION - <today>`.
#
# dev only takes pull requests, so this commit goes through one like any
# other. Once it is merged, `make ship` opens the dev -> master pull request,
# and that one's merge starts .github/workflows/release.yml.
set -euo pipefail

# A release is X.Y.Z or a pre-release of it. The guide check below looks for
# the same pre-releases on dev, so a kind added here reaches it too.
stable='[0-9]+\.[0-9]+\.[0-9]+'
pre_release="$stable-(alpha|beta|rc)\.[0-9]+"
version="${1:-}"
if ! grep -qE "^($stable|$pre_release)\$" <<<"$version"; then
  echo "usage: make release VERSION=X.Y.Z   (or X.Y.Z-alpha.N, -beta.N, -rc.N)" >&2
  exit 2
fi

cd "$(dirname "$0")/.."
die() { echo "$1" >&2; exit 1; }

[ -z "$(git status --porcelain)" ] || die "the working tree has changes; commit or stash them first"
git fetch --quiet origin dev
if git ls-remote --exit-code --tags origin "refs/tags/$version" >/dev/null; then
  die "tag $version already exists on origin"
fi
current="$(git show origin/dev:Cargo.toml | sed -n 's/^version = "\(.*\)"$/\1/p' | head -1)"
[ "$current" != "$version" ] || die "dev is already at $version"

# .github/workflows/docs.yml deploys the docs site only for a version without
# a `-`, so the guide first goes live with the next stable release and must not
# name a pre-release by then. mkdocs builds the pages from docs/docs, since
# mkdocs.yml sets no docs_dir, and theme overrides from docs/overrides. The
# check reads the whole folder that holds mkdocs.yml, the file the Makefile
# passes to mkdocs with -f, so it covers both, and a page moved anywhere inside
# it. It refuses when dev lacks mkdocs.yml, since git grep reads a missing
# folder as no match, and a site moved out of docs/ can leave files such as
# rust-version-checklist.md behind. The changelog page holds a heading and a
# `--8<--` include of the root CHANGELOG.md, so the grep never sees the
# versions CHANGELOG.md lists. README.md stays out, as its docs.rs links name a
# caret requirement a stable release satisfies. Without --no-pager, git pages
# matches bound for a terminal, so make release can stop at the pager's
# prompt, and less may wipe the lines on exit.
mkdocs_yml=docs/mkdocs.yml
guide="$(dirname "$mkdocs_yml")"
if [[ "$version" != *-* ]]; then
  git cat-file -e "origin/dev:$mkdocs_yml" 2>/dev/null ||
    die "dev has no $mkdocs_yml; set mkdocs_yml= in scripts/release-pr.sh to the file the Makefile passes to mkdocs with -f"
  if git --no-pager grep -I -nE "$pre_release" origin/dev -- "$guide" >&2; then
    die "$guide/ names a pre-release in the lines above, and $version is the release that deploys it; on dev, set each line to \"${version%%.*}\" or \`cargo add rayforce\`, and drop the pre-release paragraph"
  fi
fi

# What is released must be written down: stop if nothing sits under Unreleased.
entries="$(git show origin/dev:CHANGELOG.md | awk '/^## Unreleased$/ { on = 1; next } /^## / { on = 0 } on && /^- /' | wc -l)"
[ "$entries" -gt 0 ] || die "CHANGELOG.md has no entries under '## Unreleased'"

git switch --quiet -c "release/$version" origin/dev

# -i.bak, then remove: the one spelling of in-place sed that GNU and BSD share.
sed -i.bak \
  -e "s/^version = \"$current\"\$/version = \"$version\"/" \
  -e "s/^\(rayforce-sys = { path = \"rayforce-sys\", version = \"\)$current\"/\1$version\"/" \
  Cargo.toml
sed -i.bak "s/^## Unreleased\$/## $version - $(date -u +%Y-%m-%d)/" CHANGELOG.md
rm Cargo.toml.bak CHANGELOG.md.bak
# Only the workspace's own two entries change in the lock.
cargo update --workspace --quiet

[ "$(grep -c "\"$version\"" Cargo.toml)" -eq 2 ] || die "Cargo.toml does not carry $version twice; its layout changed"
notes="$(./scripts/changelog-section.sh "$version" | tail -n +2)"

git commit --quiet -am "release: $version"
git push --quiet -u origin "release/$version"
gh pr create --base dev --label skip-changelog --title "release: $version" --body "$notes

---
After the merge, \`make ship\` opens the \`dev\` -> \`master\` pull request; merging that one publishes."
echo "Next: get the pull request merged, then run: make ship"
