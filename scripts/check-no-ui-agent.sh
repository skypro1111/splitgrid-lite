#!/bin/sh
# Refuse a binary built with the `ui-agent` feature (crates/ui-agent): whoever can reach its
# socket can drive the app and read what it shows, so it must never ship. Both its symbols and
# one of its messages are looked for, so a stripped binary is caught too.
# Usage: scripts/check-no-ui-agent.sh <binary>
set -eu
bin="${1:?give the binary to check}"
[ -f "$bin" ] || { echo "no $bin" >&2; exit 2; }
if nm "$bin" 2>/dev/null | grep -q -e 'ui_agent' -e 'gpui_agent' \
  || grep -q -a -F 'waiting for the first recorded frame' "$bin"; then
  echo "refused: $bin was built with the ui-agent feature" >&2
  exit 1
fi
