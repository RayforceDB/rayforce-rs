#!/usr/bin/env bash
# Test the release scripts end to end: `make release` (scripts/release-pr.sh),
# scripts/check-guide.sh, and the check .github/workflows/release-pr.yml runs on
# the dev -> master pull request, against the deploy rule in
# .github/workflows/docs.yml; and the label scripts/announce-release.sh gives a
# pre-release.
#
# Each case runs in a scratch repository seeded from a snapshot of this worktree
# as it stands, with no history: its tracked files, tmp/ left out, and the
# untracked files under the paths the release scripts read.
# `make release` runs in a clone of a scratch bare origin. gh, cargo and curl
# are stubs first on PATH, and git reads no global or system config, so the test
# reaches no network and runs none of the user's hooks. Every scratch file sits
# in one directory under tmp/, removed on exit.
#
# Needs bash, git, make, perl, ruby (to read the workflows' YAML) and tar.
# usage: make test-scripts
set -uo pipefail

# A variable git sets for a hook, GIT_INDEX_FILE or GIT_DIR, would point the
# scratch repositories' git at this one. An outer make's flags, -i or -k among
# them, would reach the scratch makes, and the MKDOCS_YML it exports would let
# check-guide.sh run outside make. A GIT_TEMPLATE_DIR would copy its hooks into
# every scratch repository.
# shellcheck disable=SC2046 # one variable name per word
unset $(git rev-parse --local-env-vars) MAKEFLAGS MFLAGS MAKELEVEL MKDOCS_YML GIT_TEMPLATE_DIR

repo="$(cd "$(dirname "$0")/.." && pwd -P)"
made_tmp=
[ -d "$repo/tmp" ] || { mkdir "$repo/tmp" && made_tmp=1; } || exit 1
work="$(mktemp -d "$repo/tmp/test-release.XXXXXX")" || exit 1
cleanup() {
  rm -rf "$work"
  [ -z "$made_tmp" ] || rmdir "$repo/tmp" 2>/dev/null || true
}
trap cleanup EXIT
trap 'exit 1' HUP INT TERM

# The snapshot: the worktree as it stands, through a scratch index, before git
# stops reading the user's config, so the user's ignore rules still apply. Not
# `git add -A`, which refuses a pathspec naming an ignored tmp/. The objects it
# writes go to a scratch store that borrows the repository's as an alternate,
# so the repository gains none. Untracked files come only from the paths the
# release scripts read: every seed holds the whole snapshot, so a large
# untracked file elsewhere would be copied into each.
(
  cd "$repo" || exit 1
  cp "$(git rev-parse --git-path index)" "$work/index" || exit 1
  mkdir "$work/objects" || exit 1
  GIT_ALTERNATE_OBJECT_DIRECTORIES="$(git rev-parse --path-format=absolute --git-common-dir)/objects" || exit 1
  export GIT_ALTERNATE_OBJECT_DIRECTORIES GIT_INDEX_FILE="$work/index" GIT_OBJECT_DIRECTORY="$work/objects"
  { git ls-files -z --cached -- . ':(exclude)tmp' &&
    git ls-files -z --others --exclude-standard -- Makefile Cargo.toml CHANGELOG.md scripts docs .github; } |
    git update-index -z --add --remove --stdin || exit 1
  tree="$(git write-tree)" || exit 1
  git archive --format=tar "$tree" >"$work/snapshot.tar"
) || exit 1

export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null \
  GIT_AUTHOR_NAME=test-release GIT_AUTHOR_EMAIL=test-release@example.invalid \
  GIT_COMMITTER_NAME=test-release GIT_COMMITTER_EMAIL=test-release@example.invalid
# git looks for a repository no higher than the scratch directory: a scratch
# repository that failed to start must not find this one above it.
export GIT_CEILING_DIRECTORIES="$work"

mkdir "$work/bin"
cat >"$work/bin/gh" <<'EOF'
#!/usr/bin/env bash
echo "gh stub: $*" >>"$GH_LOG"
echo "https://example.invalid/pull/1"
EOF
cat >"$work/bin/cargo" <<'EOF'
#!/usr/bin/env bash
echo "cargo stub: $*" >>"$CARGO_LOG"
EOF
cat >"$work/bin/curl" <<'EOF'
#!/usr/bin/env bash
echo "curl stub: $*" >>"$CURL_LOG"
exit 1
EOF
chmod +x "$work/bin/gh" "$work/bin/cargo" "$work/bin/curl"
export PATH="$work/bin:$PATH" GH_LOG="$work/gh.log" CARGO_LOG="$work/cargo.log" CURL_LOG="$work/curl.log"
stubs_first() {
  local tool
  for tool in gh cargo curl; do
    if [ "$(command -v "$tool")" != "$work/bin/$tool" ]; then
      echo "test-release: the $tool stub is not first on PATH" >&2
      exit 1
    fi
  done
}
stubs_first

# The grammar and its kinds, read from check-guide.sh, so a kind added there
# needs no edit here. `added` is a kind a case adds to the grammar, `off` one
# that stays outside it; neither is in the grammar already.
grammar="$("$repo/scripts/check-guide.sh" --grammar)" || exit 1
kinds="$(sed -n 's/.*-(\([a-z|]*\)).*/\1/p' <<<"$grammar")"
[ -n "$kinds" ] || { echo "test-release: no kinds in $grammar" >&2; exit 1; }
pre="[0-9]+\.[0-9]+\.[0-9]+-($kinds)[.0-9]*"
absent() { # kinds; prints the first the grammar lacks
  local kind
  for kind in "$@"; do
    case "|$kinds|" in *"|$kind|"*) ;; *) echo "$kind" && return ;; esac
  done
  echo "test-release: the grammar holds every kind of: $*" >&2
  return 1
}
added="$(absent pre dev next)" || exit 1
off="$(absent gamma delta omega)" || exit 1
inject='rayforce = { version = "2.0.0-beta.7", features = ["test"] }'
page=docs/docs/content/get-started/installation.md

# States of a seeded repository, each run in a fresh copy of the snapshot.
# Every seed starts as dev before a release: at 1.9.0, with one changelog entry
# under Unreleased, whatever this worktree's Cargo.toml and CHANGELOG.md hold.
set_version() {
  V="$1" perl -pi -e 's/^version = "[^"]*"$/version = "$ENV{V}"/;
    s/^(rayforce-sys = \{ path = "rayforce-sys", version = ")[^"]*"/$1$ENV{V}"/' Cargo.toml
}
before_release() {
  set_version 1.9.0
  printf '# Changelog\n\n## Unreleased\n\n### Added\n\n- **An entry.** For the notes.\n' >CHANGELOG.md
}
# Cargo.toml carries the version and the changelog its section, as dev does
# once the release pull request is merged.
at_version() {
  set_version "$1"
  V="$1" perl -pi -e 's/^## Unreleased$/## $ENV{V} - 2026-12-11/' CHANGELOG.md
}
# A TOML block on the installation page, holding $1.
# shellcheck disable=SC2016 # a Markdown fence, not a command
add_line() { printf '\n```toml\n%s\n```\n' "$1" >>"$page"; }
clean_guide() {
  grep -rlE "$pre" docs | xargs -r perl -pi -e "s/$pre/2/g"
  ! grep -rqE "$pre" docs || { echo "test-release: clean_guide left a pre-release" >&2; exit 1; }
}
beta_guide() {
  clean_guide
  add_line "$inject"
}
no_site() {
  beta_guide
  rm docs/mkdocs.yml
}
# The guide names $GUIDE_V.
guide_names() {
  clean_guide
  add_line "rayforce = \"$GUIDE_V\""
}

# A repository holding the snapshot after "$@" ran in it, as one commit on dev.
seed() { # dir, command...
  local dir="$1"
  shift
  mkdir -p "$dir"
  tar -x -C "$dir" -f "$work/snapshot.tar"
  (cd "$dir" && before_release && "$@") || { echo "test-release: seeding $dir failed" >&2; exit 1; }
  if ! { git -C "$dir" init -q -b dev && git -C "$dir" add -A && git -C "$dir" commit -q -m snapshot; }; then
    echo "test-release: committing $dir failed" >&2
    exit 1
  fi
}

pass=0
failed=0
check() { # name, command...
  local name="$1"
  shift
  if "$@"; then
    echo "PASS  $name"
    pass=$((pass + 1))
  else
    echo "FAIL  $name"
    failed=$((failed + 1))
  fi
}
has() { grep -qF -- "$2" "$1"; }
lacks() { ! grep -qF -- "$2" "$1"; }

# make release: dev on a scratch bare origin, make run in a clone of it.
release_case() { # name, version, state
  local d="$work/release-$1"
  seed "$d/seed" eval "$3"
  if ! { git init -q --bare "$d/origin.git" && git -C "$d/seed" push -q "$d/origin.git" dev &&
    git clone -q -b dev "$d/origin.git" "$d/clone"; }; then
    echo "test-release: making the scratch origin $d/origin.git failed" >&2
    exit 1
  fi
  [ "$(git -C "$d/clone" remote get-url origin)" = "$d/origin.git" ] ||
    { echo "test-release: origin is not the scratch bare repository" >&2; exit 1; }
  stubs_first
  : >"$GH_LOG"
  (cd "$d/clone" && make release VERSION="$2") >"$d/out" 2>"$d/err"
  echo $? >"$d/rc"
  cp "$GH_LOG" "$d/gh.log"
  git -C "$d/origin.git" branch --list "release/$2" >"$d/branches"
}
proceeds() { [ "$(cat "$work/release-$1/rc")" = 0 ]; }
stops() { ! proceeds "$1"; }
no_gh() { [ ! -s "$work/release-$1/gh.log" ]; }
pushed() { [ -s "$work/release-$1/branches" ]; }
not_pushed() { ! pushed "$1"; }

release_case stable-beta 2.0.0 beta_guide
check "make release, stable VERSION, beta guide: stops" stops stable-beta
check "  prints the guide's line" has "$work/release-stable-beta/err" "$inject"
check "  says it names a pre-release" has "$work/release-stable-beta/err" "names a pre-release"
check "  no gh call" no_gh stable-beta
check "  no release branch pushed" not_pushed stable-beta

release_case stable-clean 2.0.0 clean_guide
check "make release, stable VERSION, clean guide: proceeds" proceeds stable-clean
check "  gh pr create ran (stub)" has "$work/release-stable-clean/gh.log" "gh stub: pr create --base dev"
check "  release/2.0.0 pushed" pushed stable-clean

release_case pre-beta 2.0.0-beta.8 beta_guide
check "make release, pre-release VERSION, beta guide: skips the check" proceeds pre-beta
check "  gh pr create ran (stub)" has "$work/release-pre-beta/gh.log" "gh stub: pr create --base dev"
check "  no guide lines printed" lacks "$work/release-pre-beta/err" "$inject"

release_case no-site 2.0.0 no_site
check "make release, stable VERSION, site missing: stops" stops no-site
check "  names the missing config" has "$work/release-no-site/err" "has no docs/mkdocs.yml"
check "  no gh call" no_gh no-site

release_case bad-kind "2.0.0-$off.1" clean_guide
check "make release, VERSION outside the grammar: stops" stops bad-kind
check "  prints the usage line" has "$work/release-bad-kind/err" "usage: make release"
check "  prints the grammar check-guide.sh owns" has "$work/release-bad-kind/err" "$grammar"
check "  no gh call" no_gh bad-kind

# A field of a workflow's step, found by the step's name: `run` for its script,
# `with path` for an input. It stops the test, naming what it did not find.
workflow_step() { # workflow, job, step name, key...
  ruby -ryaml -e '
    file, job, name, *keys = ARGV
    steps = YAML.load_file(file).dig("jobs", job, "steps") || []
    step = steps.find { |s| s["name"] == name } or
      abort "test-release: #{file} has no step named #{name.inspect} in job #{job}"
    value = step.dig(*keys) or abort "test-release: #{file}: step #{name.inspect} has no #{keys.join(" ")}"
    print value
  ' "$@"
}

# release-pr.yml: the check step's script, run as Actions runs a step that
# names no shell, `bash -e`, where actions/checkout leaves the pull request's head.
workflow_step "$repo/.github/workflows/release-pr.yml" version \
  "Check the pull request is a release of dev" run >"$work/step.sh" || exit 1

step_case() { # name, version, state
  local d="$work/step-$1"
  seed "$d" eval "$3 && at_version $2"
  (cd "$d" && TITLE="$2" HEAD_REF=dev HEAD_REPO=o/r GITHUB_REPOSITORY=o/r \
    bash -e "$work/step.sh") >"$d.out" 2>"$d.err"
  echo $? >"$d.rc"
}
src() { [ "$(cat "$work/step-$1.rc")" = "$2" ]; }

step_case stable-beta 2.0.0 beta_guide
check "release-pr.yml, stable version, beta guide: fails" src stable-beta 1
check "  ::error:: annotation" has "$work/step-stable-beta.out" "::error::"
check "  prints the guide's line" has "$work/step-stable-beta.err" "$inject"

step_case stable-clean 2.0.0 clean_guide
check "release-pr.yml, stable version, clean guide: OK" src stable-clean 0
check "  OK: releases 2.0.0" has "$work/step-stable-clean.out" "OK: releases 2.0.0"

step_case pre-beta 2.0.0-beta.8 beta_guide
check "release-pr.yml, pre-release version, beta guide: skips the check" src pre-beta 0
check "  OK: releases 2.0.0-beta.8" has "$work/step-pre-beta.out" "OK: releases 2.0.0-beta.8"
check "  no guide lines printed" lacks "$work/step-pre-beta.err" "$inject"

step_case no-site 2.0.0 no_site
check "release-pr.yml, missing docs/mkdocs.yml: fails" src no-site 1
check "  ::error:: annotation" has "$work/step-no-site.out" "::error::"
check "  names the missing config" has "$work/step-no-site.err" "has no docs/mkdocs.yml"

# A version outside the release grammar is refused on both paths, before the
# pre-release skip could let it through.
for v in 2.0.0-rc1 "2.0.0-$off.1" 2.0.0-beta; do
  step_case "outside-$v" "$v" clean_guide
  check "release-pr.yml, $v outside the grammar: fails" src "outside-$v" 1
  check "  says it is not a release version" has "$work/step-outside-$v.err" "'$v' is not a release version"
  check "  no OK line" lacks "$work/step-outside-$v.out" "OK: releases"
done
release_case outside 2.0.0-beta clean_guide
check "make release 2.0.0-beta, outside the grammar: stops" stops outside
check "  prints the usage line" has "$work/release-outside/err" "usage: make release"
check "  no gh call" no_gh outside
# A version of two lines, one a release, is not one.
release_case two-lines $'2.0.0\nx' clean_guide
check "make release, a VERSION of two lines: stops" stops two-lines
check "  prints the usage line" has "$work/release-two-lines/err" "usage: make release"
check "  no gh call" no_gh two-lines

# The guide check finds a pre-release written without its number, which a
# version requirement and `cargo add` both take, on both paths.
names_line() { clean_guide && add_line "$GUIDE_LINE"; }
n=0
for GUIDE_LINE in 'rayforce = "2.0.0-beta"' 'cargo add rayforce@2.0.0-rc' 'rayforce = "2.0.0-beta1"'; do
  n=$((n + 1))
  release_case "unnumbered-$n" 2.0.0 names_line
  check "make release 2.0.0, guide names $GUIDE_LINE: stops" stops "unnumbered-$n"
  check "  prints the guide's line" has "$work/release-unnumbered-$n/err" "$GUIDE_LINE"
  check "  no gh call" no_gh "unnumbered-$n"
  step_case "unnumbered-$n" 2.0.0 names_line
  check "release-pr.yml 2.0.0, guide names $GUIDE_LINE: fails" src "unnumbered-$n" 1
  check "  prints the guide's line" has "$work/step-unnumbered-$n.err" "$GUIDE_LINE"
done

# It takes no toolchain name, target triple or distribution package version
# for a pre-release.
GUIDE_LINE='rustup toolchain install 1.85.0-aarch64-apple-darwin
rustup target add x86_64-unknown-linux-gnu riscv64gc-unknown-linux-gnu
clang 18.1.3-1ubuntu1, libclang 1:18.1.3-1'
release_case triples 2.0.0 names_line
check "make release 2.0.0, guide names toolchains and triples: proceeds" proceeds triples
step_case triples 2.0.0 names_line
check "release-pr.yml 2.0.0, guide names toolchains and triples: OK" src triples 0

# make check-guide, run in the seeded repositories above.
guide() { # name, dir, version, ref
  (cd "$work/$2" && make -s check-guide VERSION="$3" REF="$4") >"$work/mcg-$1.out" 2>"$work/mcg-$1.err"
  echo $? >"$work/mcg-$1.rc"
}
gok() { [ "$(cat "$work/mcg-$1.rc")" = 0 ]; }
gfails() { ! gok "$1"; }

guide badref step-stable-clean 2.0.0 nosuchref
check "make check-guide, unknown ref: fails" gfails badref
check "  says it names no commit" has "$work/mcg-badref.err" "nosuchref names no commit"

# check-guide.sh owns the deploy rule: a version with a `-` skips.
guide rc-beta step-stable-beta 2.1.0-rc.1 HEAD
check "make check-guide 2.1.0-rc.1 HEAD, beta guide: passes" gok rc-beta
check "  prints no guide line" lacks "$work/mcg-rc-beta.err" "$inject"
guide stable-beta step-stable-beta 2.0.0 HEAD
check "make check-guide 2.0.0 HEAD, beta guide: fails" gfails stable-beta
check "  prints the guide's line" has "$work/mcg-stable-beta.err" "$inject"
guide stable-clean step-stable-clean 2.0.0 HEAD
check "make check-guide 2.0.0 HEAD, clean guide: passes" gok stable-clean

# make hands VERSION over as typed: a `$`, a backquote or a double quote in it
# reaches check-guide.sh, which refuses it, on release-pr.yml's call and make
# release's.
# shellcheck disable=SC2016 # a make function, for make to leave alone
dollar='2.0.0$(shell printf \\055)beta.1'
backquote="2.0.0\`printf '\\055'\`beta.1"
quote='2.0.0" HEAD; true "'
guide dollar step-stable-beta "$dollar" HEAD
check "make check-guide, VERSION with a make function: fails" gfails dollar
check "  says it is not a release version" has "$work/mcg-dollar.err" "is not a release version"
guide backquote step-stable-beta "$backquote" HEAD
check "make check-guide, VERSION with a backquote: fails" gfails backquote
check "  says it is not a release version" has "$work/mcg-backquote.err" "is not a release version"
guide quote step-stable-beta "$quote" HEAD
check "make check-guide, VERSION with a double quote: fails" gfails quote
check "  says it is not a release version" has "$work/mcg-quote.err" "is not a release version"
release_case dollar "$dollar" beta_guide
check "make release, VERSION with a make function: stops" stops dollar
check "  prints the usage line" has "$work/release-dollar/err" "usage: make release"
check "  no gh call" no_gh dollar

# check-guide.sh called directly.
script() { # name, dir, args...
  local name="$1" dir="$2"
  shift 2
  (cd "$work/$dir" && ./scripts/check-guide.sh "$@") >"$work/cg-$name.out" 2>"$work/cg-$name.err"
  echo $? >"$work/cg-$name.rc"
}
grc() { [ "$(cat "$work/cg-$1.rc")" = "$2" ]; }

script no-make step-stable-clean 2.0.0 HEAD
check "check-guide.sh 2.0.0 HEAD outside make: exits 1" grc no-make 1
check "  says to run it through make" has "$work/cg-no-make.err" "run it through make"

script outside step-stable-clean 2.0.0-beta HEAD
check "check-guide.sh 2.0.0-beta HEAD, outside the grammar: exits 2" grc outside 2
check "  says it is not a release version" has "$work/cg-outside.err" "'2.0.0-beta' is not a release version"
script two-lines step-stable-clean $'2.0.0\nx' HEAD
check "check-guide.sh, a version of two lines: exits 2" grc two-lines 2

# Usage: --grammar, or exactly <version> <ref>.
script grammar step-stable-clean --grammar
check "check-guide.sh --grammar: exits 0" grc grammar 0
usage_case() { # name, args...
  local name="$1"
  shift
  script "usage-$name" step-stable-clean "$@"
  check "check-guide.sh usage, $name: exits 2" grc "usage-$name" 2
  check "  prints the usage line" has "$work/cg-usage-$name.err" "usage:"
}
usage_case "no arguments"
usage_case "ref alone" HEAD
usage_case "three arguments" 2.0.0 HEAD extra
usage_case "version starts with -" -x HEAD
usage_case "empty version" "" HEAD
usage_case "ref starts with -" 2.0.0 --output=x
usage_case "--grammar with more" --grammar HEAD

# docs.yml and check-guide.sh agree on which versions deploy: run docs.yml's
# step on Cargo.toml at each version, and make check-guide on a beta guide; it
# refuses exactly the versions docs.yml deploys.
workflow_step "$repo/.github/workflows/docs.yml" build \
  "Read whether the version is a pre-release" run >"$work/docs-step.sh" || exit 1
for v in 2.0.0 3.1.4 2.0.0-beta.1 2.1.0-rc.1 2.0.0-alpha.3; do
  d="$work/agree-$v"
  seed "$d" eval "beta_guide && at_version $v"
  (cd "$d" && GITHUB_OUTPUT="$d.gh-output" bash -e "$work/docs-step.sh") >/dev/null 2>&1
  if (cd "$d" && make -s check-guide VERSION="$v" REF=HEAD) >/dev/null 2>&1; then got=passes; else got=fails; fi
  if grep -qx 'prerelease=false' "$d.gh-output"; then want=fails; else want=passes; fi
  check "$v: make check-guide $want, as docs.yml $([ "$want" = fails ] && echo deploys || echo skips) it" \
    test "$got" = "$want"
done

# One owner of the skip: docs.yml set to deploy -rc.N, mirrored by one edit of
# the skip in check-guide.sh, reaches both callers. The guide names a beta.
rc_deploys() {
  GUIDE_V=2.1.0-beta.2 guide_names
  perl -pi -e 's/^(\s*)\*-\*\) exit 0 ;;$/$1*-alpha.* | *-beta.*) exit 0 ;;/' scripts/check-guide.sh
}
release_case rc-deploys 2.1.0-rc.1 rc_deploys
check "rc deploys: the skip in check-guide.sh took the edit" \
  grep -q 'alpha.\* | \*-beta.\*) exit 0' "$work/release-rc-deploys/clone/scripts/check-guide.sh"
check "rc deploys: make release 2.1.0-rc.1 stops" stops rc-deploys
check "  prints the beta line" has "$work/release-rc-deploys/err" 'rayforce = "2.1.0-beta.2"'
check "  no gh call" no_gh rc-deploys
step_case rc-deploys 2.1.0-rc.1 rc_deploys
check "rc deploys: release-pr.yml 2.1.0-rc.1 fails" src rc-deploys 1
check "  no OK line" lacks "$work/step-rc-deploys.out" "OK: releases"
release_case rc-deploys-beta 2.1.0-beta.3 rc_deploys
check "rc deploys: a beta VERSION still skips" proceeds rc-deploys-beta

# The advice names the version's own major: a 3.0.0 release whose guide names
# 3.0.0-beta.2.
v3_guide() { GUIDE_V=3.0.0-beta.2 guide_names; }
step_case v3 3.0.0 v3_guide
check "release-pr.yml 3.0.0, guide names 3.0.0-beta.2: fails" src v3 1
check "  advice says \"3\"" has "$work/step-v3.err" 'set each line to "3"'
check "  names 3.0.0 as the release that deploys it" has "$work/step-v3.err" "3.0.0 is the release that deploys it"
check "  never says \"2\"" lacks "$work/step-v3.err" '"2"'
release_case v3 3.0.0 v3_guide
check "make release 3.0.0: stops" stops v3
check "  advice says \"3\"" has "$work/release-v3/err" 'set each line to "3"'

# A kind added in check-guide.sh reaches make release's check and its text.
add_kind() {
  clean_guide
  K="$added" perl -pi -e 's/-\(([a-z|]+)\)/-($1|$ENV{K})/' scripts/check-guide.sh
}
release_case kind-added "2.0.0-$added.1" add_kind
check "kind '$added' added: make release 2.0.0-$added.1 proceeds" proceeds kind-added
release_case kind-added-off "2.0.0-$off.1" add_kind
check "kind '$added' added: make release 2.0.0-$off.1 stops" stops kind-added-off
check "  the usage text names $added" has "$work/release-kind-added-off/err" "$kinds|$added)"

# announce-release.sh labels a pre-release with its kind, for each kind the
# grammar names and for one added to it, and a stable release with none.
announce_case() { # name, version, state
  local d="$work/announce-$1"
  seed "$d" eval "$3 && at_version $2"
  stubs_first
  (cd "$d" && ZULIP_BOT_API_KEY='' ./scripts/announce-release.sh "$2" 1) >"$d.out" 2>"$d.err"
}
heading() { [ "$(head -1 "$work/announce-$1.out")" = "**$2New Rayforce-Rs Version is Released!**" ]; }
IFS='|' read -ra kind_list <<<"$kinds"
for kind in "${kind_list[@]}"; do
  announce_case "$kind" "2.0.0-$kind.1" clean_guide
  label="$(tr '[:lower:]' '[:upper:]' <<<"$kind")"
  check "announce-release.sh 2.0.0-$kind.1: labelled [$label]" heading "$kind" "[$label] "
done
announce_case "added-$added" "2.0.0-$added.1" add_kind
label="$(tr '[:lower:]' '[:upper:]' <<<"$added")"
check "kind '$added' added: announce-release.sh 2.0.0-$added.1 labelled [$label]" heading "added-$added" "[$label] "
announce_case stable 2.0.0 clean_guide
check "announce-release.sh 2.0.0: no label" heading stable ""
check "  curl never ran" test ! -s "$CURL_LOG"

# check-guide.sh without its exec bit stops both callers.
noexec() { clean_guide && chmod -x scripts/check-guide.sh; }
release_case noexec 2.0.0 noexec
check "no exec bit: make release stops" stops noexec
check "  no gh call" no_gh noexec
step_case noexec 2.0.0 noexec
check "no exec bit: release-pr.yml fails" src noexec 1

# The step's ::error:: holds for every way check-guide.sh fails, at any
# version: it points at the lines above for the reason and guesses none.
step_case noexec-pre 2.0.0-beta.8 noexec
check "no exec bit, pre-release: release-pr.yml fails" src noexec-pre 1
blames_nothing() { # step name
  local out="$work/step-$1.out"
  grep -q '^::error::' "$out" &&
    grep '^::error::' "$out" | grep -qF 'above' &&
    ! grep '^::error::' "$out" | grep -qE "dev's docs|fix them on dev|deploys the docs site"
}
check "beta guide: ::error:: points above, blames no cause" blames_nothing stable-beta
check "site missing: ::error:: points above, blames no cause" blames_nothing no-site
check "no exec bit: ::error:: points above, blames no cause" blames_nothing noexec
check "no exec bit, pre-release: ::error:: points above, blames no cause" blames_nothing noexec-pre
check "  names the version" has "$work/step-noexec-pre.out" "2.0.0-beta.8"

# docs.yml uploads the site mkdocs builds: the folder of the Makefile's
# MKDOCS_YML, as make reads it, then site/, since mkdocs.yml sets no site_dir.
# shellcheck disable=SC2016 # a make variable, for make to expand
mkdocs_yml="$(cd "$repo" && make -s -f Makefile -f - mkdocs-yml <<<'mkdocs-yml: ; @echo $(MKDOCS_YML)')" || exit 1
upload="$(workflow_step "$repo/.github/workflows/docs.yml" build "Upload artifact" with path)" || exit 1
check "docs.yml uploads $upload, the site $mkdocs_yml builds" test "$upload" = "$(dirname "$mkdocs_yml")/site"
no_site_dir() { [ -f "$1" ] && ! grep -q '^site_dir:' "$1"; }
check "  $mkdocs_yml sets no site_dir" no_site_dir "$repo/$mkdocs_yml"

# The Makefile's MKDOCS_YML names the site's config for mkdocs, make
# check-guide and make release: moved there, it moves for all three. The check
# above ties docs.yml's upload path to it.
site_moved() {
  beta_guide
  mv docs site
  perl -pi -e 's{^export MKDOCS_YML := docs/mkdocs\.yml$}{export MKDOCS_YML := site/mkdocs.yml}' Makefile
  grep -qx 'export MKDOCS_YML := site/mkdocs.yml' Makefile
}
step_case site-moved 2.0.0 site_moved
check "site moved: release-pr.yml 2.0.0 fails" src site-moved 1
check "  prints the line from site/" has "$work/step-site-moved.err" "site/docs/content/get-started/installation.md"
guide site-moved step-site-moved 2.0.0 HEAD
check "site moved: make check-guide 2.0.0 HEAD fails" gfails site-moved
check "  prints the line from site/" has "$work/mcg-site-moved.err" "site/docs/content/get-started/installation.md"
check "  docs-build passes site/mkdocs.yml to mkdocs" \
  eval "(cd '$work/step-site-moved' && make -n docs-build) | grep -qF -- '-f site/mkdocs.yml'"
release_case site-moved 2.0.0 site_moved
check "site moved: make release 2.0.0 stops" stops site-moved
check "  prints the line from site/" has "$work/release-site-moved/err" "site/docs/content/get-started/installation.md"

echo "passed $pass, failed $failed"
[ "$failed" -eq 0 ]
