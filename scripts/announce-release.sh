#!/bin/bash

# Usage: ZULIP_BOT_API_KEY=... ./announce-release.sh VERSION [DEBUG]
#
# Posts VERSION's section of the changelog to Zulip. The bot's key is read from
# the environment, not an argument: a process's arguments are visible to every
# other process on the machine. Pass DEBUG=1 as the second argument to print the
# message instead of sending it.

VERSION=${1}
DEBUG=${2}
BOT_API_KEY=${ZULIP_BOT_API_KEY}

if [ -z "$VERSION" ]; then
  echo "Error: VERSION is required"
  echo "Usage: ZULIP_BOT_API_KEY=... $0 VERSION [DEBUG]"
  exit 1
fi

if [ -z "$BOT_API_KEY" ] && [ "$DEBUG" != 1 ]; then
  echo "Error: ZULIP_BOT_API_KEY is not set"
  exit 1
fi

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

CHANGELOG_CONTENT=$("${SCRIPT_DIR}/changelog-section.sh" "${VERSION}") || exit 1

# A pre-release is labelled with its kind, the word after the `-`, so a kind
# added to the grammar in check-guide.sh gets its label with no list here.
LABEL=""
case "${VERSION}" in
  *-*)
    KIND="${VERSION#*-}"
    LABEL="[$(tr '[:lower:]' '[:upper:]' <<<"${KIND%%.*}")] "
    ;;
esac

CONTENT="**${LABEL}New Rayforce-Rs Version is Released!**

**[🔗 crates.io](https://crates.io/crates/rayforce/${VERSION})** | **[🔗 docs.rs](https://docs.rs/rayforce/${VERSION})** | **[🔗 GitHub](https://github.com/RayforceDB/rayforce-rs/releases/tag/${VERSION})**"

if [ -n "${CHANGELOG_CONTENT}" ]; then
  CONTENT="${CONTENT}

${CHANGELOG_CONTENT}"
fi

if [ "$DEBUG" == 1 ]; then
  echo "${CONTENT}"
  exit 0
fi

# The key goes to curl on stdin (-K -), so it is in no process's arguments. The
# text is URL-encoded: sent with -d, an `&` or `+` in a changelog entry would cut
# or change the message.
curl --fail-with-body -sS -X POST https://rayforcedb.zulipchat.com/api/v1/messages \
  -K - <<<"user = \"releases-bot@rayforcedb.zulipchat.com:${BOT_API_KEY}\"" \
  -d type=stream \
  -d "to=Announcements" \
  -d topic="Rayforce-Rs" \
  --data-urlencode "content=${CONTENT}" || {
    echo "Error: Zulip did not accept the announcement" >&2
    exit 1
  }

echo ""
echo "✅ Announcement sent to Zulip!"
