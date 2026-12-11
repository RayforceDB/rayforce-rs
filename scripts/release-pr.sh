#!/usr/bin/env bash
# Open the pull request that sets VERSION on dev: a branch off dev's head with
# the version bumped in Cargo.toml and Cargo.lock, and the changelog's
# `## Unreleased` entries moved under `## VERSION - <today>`.
#
# dev only takes pull requests, so this commit goes through one like any
# other. Once it is merged, `make ship` opens the dev -> master pull request,
# and that one's merge starts .github/workflows/release.yml.
set -euo pipefail

version="${1:-}"
if ! grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$' <<<"$version"; then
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

# A pre-release does not deploy the docs site (.github/workflows/docs.yml), so
# the guide first goes live with the next stable release, and must not name a
# pre-release by then. The changelog page only includes the root CHANGELOG.md,
# so released pre-releases there are not matched; README.md stays out, as its
# docs.rs links name a caret requirement a stable release satisfies. A guide
# that moved would match nothing, so its absence stops the release too.
if [[ "$version" != *-* ]]; then
  git cat-file -e origin/dev:docs/docs/content 2>/dev/null ||
    die "dev has no docs/docs/content; point this check at the guide's new place"
  if git grep -nE '[0-9]+\.[0-9]+\.[0-9]+-(alpha|beta|rc)\.[0-9]+' origin/dev -- docs/docs/content >&2; then
    die "the guide names a pre-release (above), and $version is the release that deploys it: on dev, set each line to \"${version%%.*}\" or \`cargo add rayforce\`, and drop the pre-release paragraph"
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
