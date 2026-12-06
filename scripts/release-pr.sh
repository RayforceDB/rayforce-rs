#!/usr/bin/env bash
# Open the pull request that releases VERSION: a branch off master's head with
# the version bumped in Cargo.toml and Cargo.lock, and the changelog's
# `## Unreleased` entries moved under `## VERSION - <today>`.
#
# master only takes pull requests, so the release commit goes through one like
# any other. Once it is merged, `make tag` tags it, and the tag starts
# .github/workflows/release.yml.
set -euo pipefail

version="${1:-}"
if ! grep -qE '^[0-9]+\.[0-9]+\.[0-9]+(-(alpha|beta|rc)\.[0-9]+)?$' <<<"$version"; then
  echo "usage: make release VERSION=X.Y.Z   (or X.Y.Z-alpha.N, -beta.N, -rc.N)" >&2
  exit 2
fi

cd "$(dirname "$0")/.."
die() { echo "$1" >&2; exit 1; }

[ -z "$(git status --porcelain)" ] || die "the working tree has changes; commit or stash them first"
git fetch --quiet origin master
if git ls-remote --exit-code --tags origin "refs/tags/$version" >/dev/null; then
  die "tag $version already exists on origin"
fi
current="$(git show origin/master:Cargo.toml | sed -n 's/^version = "\(.*\)"$/\1/p' | head -1)"
[ "$current" != "$version" ] || die "master is already at $version"

# What is released must be written down: stop if nothing sits under Unreleased.
entries="$(git show origin/master:CHANGELOG.md | awk '/^## Unreleased$/ { on = 1; next } /^## / { on = 0 } on && /^- /' | wc -l)"
[ "$entries" -gt 0 ] || die "CHANGELOG.md has no entries under '## Unreleased'"

git switch --quiet -c "release/$version" origin/master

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
gh pr create --base master --title "release: $version" --body "$notes

---
After the merge, \`make tag\` tags the merge commit and the Release workflow publishes it."
echo "Next: get the pull request merged, then run: make tag"
