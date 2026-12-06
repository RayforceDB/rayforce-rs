#!/usr/bin/env bash
# Usage: ZULIP_BOT_API_KEY=... ./announce-coverage.sh [DEBUG]
#
# Posts the coverage that `make coverage` left in target/coverage.json to the
# Zulip stream rayforce-rs-cargo-llvm-cov: the totals in the message, the table
# per file folded under a spoiler. Pass DEBUG=1 to print the message instead.
# In CI, GITHUB_SHA, GITHUB_SERVER_URL, GITHUB_REPOSITORY and GITHUB_RUN_ID
# link the commit and the run.
set -euo pipefail

DEBUG="${1:-}"
root="$(cd "$(dirname "$0")/.." && pwd)"
json="$root/target/coverage.json"
[ -f "$json" ] || { echo "Error: $json not found; run 'make coverage' first" >&2; exit 1; }

repo_url="${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-RayforceDB/rayforce-rs}"
sha="${GITHUB_SHA:-$(git -C "$root" rev-parse HEAD)}"
where="commit [\`${sha:0:7}\`]($repo_url/commit/$sha)"
if [ -n "${GITHUB_RUN_ID:-}" ]; then
  where="$where · [CI run]($repo_url/actions/runs/$GITHUB_RUN_ID)"
fi

# One row per file, least covered first: that is where a reader should look.
CONTENT="$(jq -r --arg where "$where" '
  def pct: . * 100 | round / 100 | tostring + "%";
  .data[0] as $d
  | "**Test coverage of `rayforce` on `master`** · \($where)",
    "",
    "| | Covered | Total | Coverage |",
    "|:--|--:|--:|--:|",
    "| **Lines** | \($d.totals.lines.covered) | \($d.totals.lines.count) | **\($d.totals.lines.percent | pct)** |",
    "| Functions | \($d.totals.functions.covered) | \($d.totals.functions.count) | \($d.totals.functions.percent | pct) |",
    "| Regions | \($d.totals.regions.covered) | \($d.totals.regions.count) | \($d.totals.regions.percent | pct) |",
    "",
    "```spoiler Per file, least covered first",
    "| File | Lines | Functions | Regions |",
    "|:--|--:|--:|--:|",
    ($d.files | sort_by(.summary.lines.percent)[]
      | "| `\(.filename | sub(".*/rayforce/src/"; ""))` | \(.summary.lines.percent | pct) | \(.summary.functions.percent | pct) | \(.summary.regions.percent | pct) |"),
    "```"
' "$json")"

if [ "$DEBUG" = 1 ]; then
  echo "$CONTENT"
  exit 0
fi
[ -n "${ZULIP_BOT_API_KEY:-}" ] || { echo "Error: ZULIP_BOT_API_KEY is not set" >&2; exit 1; }

# The key goes to curl on stdin (-K -), so it is in no process's arguments.
curl --fail-with-body -sS -X POST https://rayforcedb.zulipchat.com/api/v1/messages \
  -K - <<<"user = \"releases-bot@rayforcedb.zulipchat.com:${ZULIP_BOT_API_KEY}\"" \
  -d type=stream \
  -d to=rayforce-rs-cargo-llvm-cov \
  -d topic=master \
  --data-urlencode "content=${CONTENT}" > /dev/null
echo "Coverage posted to Zulip"
