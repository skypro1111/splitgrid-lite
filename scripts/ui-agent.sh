#!/bin/sh
# Run a development build of Lite that the gpui-agent command line can see and drive
# (cargo feature `ui-agent`, src/ui_agent_host.rs), under a throwaway HOME so it never touches
# the real data dir, the running Lite, ~/.claude or real sessions.
#
#   scripts/ui-agent.sh launch [--build] [--fixture <dir>]   start it (a window opens, unfocused)
#   scripts/ui-agent.sh close                                stop it and delete its HOME
#   scripts/ui-agent.sh home                                 print its HOME
#
# --build runs `cargo build --features ui-agent` first. --fixture copies <dir> into the data dir
# (<HOME>/Library/Application Support/SplitGrid) before launching; by default the data dir starts
# empty. Then drive it with gpui-agent: `gpui-agent snapshot -i`, `gpui-agent click @e4`,
# `gpui-agent screenshot shot.png`, `gpui-agent get probe windows`; `gpui-agent skills get core`
# is the full guide. GPUI_AGENT_SESSION picks the session (default: splitgrid), so parallel agents
# can run one each. Needs the gpui-agent command line at the commit crates/ui-agent was vendored
# from:
#   cargo install --locked --git https://github.com/wsp-labs/gpui-agent --rev c9b8b63 gpui-agent-cli
# (GPUI_AGENT_BIN overrides which binary is used.)
set -eu
cd "$(dirname "$0")/.."

AGENT="${GPUI_AGENT_BIN:-gpui-agent}"
SESSION="${GPUI_AGENT_SESSION:-splitgrid}"
export GPUI_AGENT_SESSION="$SESSION"
# Where this script remembers the session's HOME, so `close` can delete it.
STATE="${TMPDIR:-/tmp}/splitgrid-ui-agent-$SESSION.home"

usage() {
  sed -n '2,18p' "$0" | sed 's/^# \{0,1\}//' >&2
  exit 2
}

need_agent() {
  command -v "$AGENT" >/dev/null 2>&1 || {
    echo "gpui-agent not found; install it with:" >&2
    echo "  cargo install --locked --git https://github.com/wsp-labs/gpui-agent --rev c9b8b63 gpui-agent-cli" >&2
    exit 1
  }
}

remove_home() {
  [ -f "$STATE" ] || return 0
  home=$(cat "$STATE")
  # Only ever a folder this script made.
  case "$home" in
    */splitgrid-ui-agent.*) rm -rf "$home" ;;
  esac
  rm -f "$STATE"
}

cmd="${1:-}"
[ $# -gt 0 ] && shift
case "$cmd" in
  launch)
    build=0
    fixture=
    while [ $# -gt 0 ]; do
      case "$1" in
        --build) build=1 ;;
        --fixture) fixture="${2:?--fixture needs a folder}"; shift ;;
        *) usage ;;
      esac
      shift
    done
    need_agent
    [ "$build" = 1 ] && cargo build --features ui-agent
    bin="$PWD/target/debug/splitgrid"
    [ -x "$bin" ] || { echo "no $bin; run with --build" >&2; exit 1; }
    "$AGENT" close >/dev/null 2>&1 || true
    remove_home
    home=$(mktemp -d "${TMPDIR:-/tmp}/splitgrid-ui-agent.XXXXXX")
    echo "$home" >"$STATE"
    data="$home/Library/Application Support/SplitGrid"
    mkdir -p "$data"
    [ -n "$fixture" ] && cp -R "$fixture/." "$data/"
    # Launched from a SplitGrid terminal, our own SPLITGRID_* would reach the app; it scrubs
    # them itself, but the agent bridge's port and token are none of its business either.
    for var in $(env | sed -n 's/^\(SPLITGRID_[A-Z_]*\)=.*/\1/p'); do
      case "$var" in SPLITGRID_DEBUG_*) ;; *) unset "$var" ;; esac
    done
    "$AGENT" launch --env HOME="$home" --env SPLITGRID_DEBUG_UI_AGENT=1 -- "$bin"
    echo "HOME $home (session $SESSION)"
    ;;
  close)
    need_agent
    "$AGENT" close || true
    remove_home
    ;;
  home)
    [ -f "$STATE" ] && cat "$STATE"
    ;;
  *)
    usage
    ;;
esac
