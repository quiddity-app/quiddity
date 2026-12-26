#!/bin/sh
# Starts the Claude Code scheduled task that looks into a full mutation run,
# through its API trigger. It sends no text: a task that Claude created refuses
# any, so the task finds the run on GitHub itself. See docs/Testing.md for the
# two secrets.
#
# Usage: wake-claude.sh
set -eu

if [ -z "${CLAUDE_FIRE_URL:-}" ] || [ -z "${CLAUDE_FIRE_TOKEN:-}" ]; then
  echo "::error::CLAUDE_FIRE_URL and CLAUDE_FIRE_TOKEN are not set, so Claude was not told" >&2
  exit 1
fi

# The token goes in a header read from stdin, so it is in no process's arguments.
# The answer is only shown when the request fails, to say why: a success names
# the session, which nobody reading a public log needs.
status=0
printf 'Authorization: Bearer %s\n' "$CLAUDE_FIRE_TOKEN" |
  curl --fail-with-body --silent --show-error --retry 3 --output answer.json \
    --header @- \
    --header 'anthropic-version: 2023-06-01' \
    --header 'anthropic-beta: experimental-cc-routine-2026-04-01' \
    --header 'Content-Type: application/json' \
    --data '{}' \
    "$CLAUDE_FIRE_URL" || status=$?
if [ "$status" -ne 0 ] && [ -f answer.json ]; then
  cat answer.json >&2
fi
rm -f answer.json
exit "$status"
