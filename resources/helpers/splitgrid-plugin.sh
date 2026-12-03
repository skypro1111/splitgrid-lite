#!/bin/sh
# SplitGrid Lite plugin-pane control (POSIX; macOS). Invoked by an agent as:
#   splitgrid-plugin.sh list                              — enabled plugins + the plugin panes here
#   splitgrid-plugin.sh <plugin> open [args...] [--zone NAME] [--at <pane>] [--split right|down]
#   splitgrid-plugin.sh <plugin> close|screenshot [--target <pane>]
#   splitgrid-plugin.sh <plugin> help                     — the plugin's own commands
#   splitgrid-plugin.sh <plugin> <command> [args...] [--target <pane>] [--timeout <ms>] [--zone NAME]
# A literal `--` ends the host's flags: words after it reach the plugin as they are.
# Forwards the argv and this shell's working directory to SplitGrid Lite (tagged with
# $SPLITGRID_TERMINAL + $SPLITGRID_PLUGIN_TOKEN) and PRINTS the JSON reply. No-op outside SplitGrid.
#
# Terminals started before plugin control existed (or before Agent integrations were switched
# on) don't have $SPLITGRID_PLUGIN_CLI / _ENDPOINT / _TOKEN in their env: open a new terminal.
[ -n "$SPLITGRID_TERMINAL" ] || { echo '{"ok":false,"error":"not_in_splitgrid"}'; exit 0; }
endpoint="$SPLITGRID_PLUGIN_ENDPOINT"
if [ -z "$endpoint" ]; then
  echo '{"ok":false,"error":"no_plugin_endpoint","message":"this terminal was started without plugin control; open a new terminal in SplitGrid Lite"}'
  exit 0
fi

# One argument as the inside of a JSON string. awk (not sed): BSD/GNU sed differ on
# multi-line input at EOF. Other control chars (ESC, BEL, ...) become \u00XX so the JSON
# stays valid; `&&` doubles a backslash portably.
json_str() {
  printf '%s' "$1" | awk 'BEGIN{ORS=""; for(i=1;i<32;i++) if(i!=9 && i!=10 && i!=13) c[sprintf("%c",i)]=sprintf("\\u%04x",i)} {gsub(/\\/,"&&"); gsub(/"/,"\\\""); gsub(/\t/,"\\t"); gsub(/\r/,"\\r"); for(k in c) if(index($0,k)) gsub(k,c[k]); if(NR>1) printf "\\n"; printf "%s",$0}'
}

argv=""
for a in "$@"; do
  esc=$(json_str "$a")
  if [ -z "$argv" ]; then argv="\"$esc\""; else argv="$argv,\"$esc\""; fi
done
cwd=$(json_str "${PWD:-$(pwd)}")

payload="{\"kind\":\"plugin\",\"terminal\":\"$SPLITGRID_TERMINAL\",\"token\":\"$SPLITGRID_PLUGIN_TOKEN\",\"cwd\":\"$cwd\",\"argv\":[$argv]}"

# Payload on stdin, never argv: argv is world-readable (ps) and this one carries the agent
# token plus whatever is being sent. The app answers within its own 32s budget.
out=$(printf '%s' "$payload" | curl -s -m 35 -X POST "$endpoint" \
  -H 'content-type: application/json' \
  --data-binary @-)
[ -n "$out" ] || out='{"ok":false,"error":"no_reply","message":"SplitGrid Lite did not answer (is it running?)"}'
printf '%s\n' "$out"
exit 0
