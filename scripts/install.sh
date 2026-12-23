#!/bin/sh
# Install a built "SplitGrid Lite.app" into /Applications and, with --restart, restart the
# running Lite on it (its windows and persistent terminals come back).
#
#   scripts/install.sh [--build] [--restart]
#
#   --build    run scripts/bundle.sh first (by default the bundle it built last is installed)
#   --restart  after installing: SIGTERM the running Lite, wait for it to exit, open the new one
#              and wait until it holds the single-instance lock
#
# The procedure is CLAUDE.md's "Installing a build into /Applications", with its two rules:
#   - never leave an old bundle anywhere under /Applications (LaunchServices once launched a
#     second instance from a leftover .old.app), so the old bundle is moved out to a temp
#     directory under $TMPDIR;
#   - never delete the bundle a running Lite was launched from: it is only ever moved.
# Nothing under /Applications is deleted, except this run's own "SplitGrid Lite.new.app" copy
# when the install fails before it is renamed into place.
#
# Meant to be run by an agent in one of Lite's own persistent terminals: the shell lives in the
# splitgrid-ptyd daemon (which holds the PTY), not in Lite, so this script keeps running while
# Lite quits. SIGHUP is ignored and every stage is also written to a log, in case the terminal
# goes away anyway (a non-persistent terminal is a child of Lite and closes with it).
#
# A Lite built before SIGTERM was handled (src/quit_signal.rs) dies on SIGTERM without its quit
# flush: it loses at most the edits of the last ~second that were still waiting to be saved,
# and the open windows aren't remembered.
#
# Paths and commands can be overridden (the script's own tests use temp directories, a dummy
# bundle and a `sleep` standing in for Lite):
#   SG_APP_SRC        the bundle to install        (target/release/SplitGrid Lite.app)
#   SG_APPLICATIONS   where it goes                (/Applications)
#   SG_DATA_DIR       Lite's data dir, for lite.lock (~/Library/Application Support/SplitGrid)
#   SG_OLD_DIR        where the old bundle is moved (a new mktemp -d under $TMPDIR)
#   SG_LSREGISTER     lsregister                   (LaunchServices' own)
#   SG_OPEN           the command that launches the installed bundle (open)
#   SG_BUILD          the --build command          (scripts/bundle.sh)
#   SG_APP_MATCH      a pattern `ps -o comm=` of a running Lite must match (*/Contents/MacOS/splitgrid)
#   SG_STOP_TIMEOUT   seconds to wait for the old Lite to exit (30)
#   SG_START_TIMEOUT  seconds to wait for the new one to take the lock (30)
set -eu

ROOT=$(cd "$(dirname "$0")/.." && pwd)
NAME="SplitGrid Lite"
SRC=${SG_APP_SRC:-"$ROOT/target/release/$NAME.app"}
APPS=${SG_APPLICATIONS:-/Applications}
DEST="$APPS/$NAME.app"
NEW="$APPS/$NAME.new.app"
DATA=${SG_DATA_DIR:-"$HOME/Library/Application Support/SplitGrid"}
LOCK="$DATA/lite.lock"
LSREGISTER=${SG_LSREGISTER:-/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister}
OPEN=${SG_OPEN:-open}
BUILD=${SG_BUILD:-"$ROOT/scripts/bundle.sh"}
APP_MATCH=${SG_APP_MATCH:-"*/Contents/MacOS/splitgrid"}
STOP_TIMEOUT=${SG_STOP_TIMEOUT:-30}
START_TIMEOUT=${SG_START_TIMEOUT:-30}
LOG="${TMPDIR:-/tmp}/splitgrid-install.log"

build=0
restart=0
for arg in "$@"; do
  case $arg in
    --build) build=1 ;;
    --restart) restart=1 ;;
    -h|--help) sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "install.sh: unknown option $arg (try --help)" >&2; exit 2 ;;
  esac
done

: >"$LOG" 2>/dev/null || LOG=/dev/null
# A stage line: to the terminal if it is still there, and to the log.
say() {
  printf 'install.sh: %s\n' "$*" 2>/dev/null || true
  printf '%s install.sh: %s\n' "$(date '+%H:%M:%S')" "$*" >>"$LOG" 2>/dev/null || true
}
die() {
  say "$*"
  exit 1
}

# The pid of the running Lite, from its lock file; nothing when none runs. A stale pid (Lite
# exited, the number reused) doesn't count: the process must be alive and look like Lite.
lite_pid() {
  [ -r "$LOCK" ] || return 0
  pid=$(tr -cd '0-9' <"$LOCK" || true)
  [ -n "$pid" ] || return 0
  kill -0 "$pid" 2>/dev/null || return 0
  comm=$(ps -p "$pid" -o comm= 2>/dev/null || true)
  # shellcheck disable=SC2254 # APP_MATCH is a pattern on purpose
  case $comm in
    $APP_MATCH) echo "$pid" ;;
  esac
}

# ── Install ─────────────────────────────────────────────────────────────────

if [ "$build" = 1 ]; then
  say "building: $BUILD"
  "$BUILD" || die "the build failed; nothing installed"
fi
[ -d "$SRC" ] || die "no bundle at $SRC (run scripts/bundle.sh, or pass --build); nothing installed"
codesign --verify --deep --strict "$SRC" || die "$SRC fails codesign --verify; nothing installed"
[ -d "$APPS" ] || die "$APPS does not exist; nothing installed"

# Where the old bundle goes: anywhere but under the apps dir (checked before anything is created).
APPS_ABS=$(cd "$APPS" && pwd -P)
outside_apps() {
  case "$1/" in
    "$APPS_ABS"/* | "$APPS"/*) return 1 ;;
  esac
}
if [ -n "${SG_OLD_DIR:-}" ]; then
  case $SG_OLD_DIR in /*) ;; *) die "SG_OLD_DIR must be an absolute path; nothing installed" ;; esac
  outside_apps "$SG_OLD_DIR" || die "SG_OLD_DIR ($SG_OLD_DIR) is inside $APPS; nothing installed"
  mkdir -p "$SG_OLD_DIR"
  OLD_DIR=$SG_OLD_DIR
else
  OLD_DIR=$(mktemp -d "${TMPDIR:-/tmp}/splitgrid-lite-old.XXXXXX")
fi
OLD_DIR=$(cd "$OLD_DIR" && pwd -P)
outside_apps "$OLD_DIR" || die "the old-bundle directory $OLD_DIR is inside $APPS; nothing installed"
OLD="$OLD_DIR/$NAME.app"
[ ! -e "$OLD" ] || die "$OLD already exists; nothing installed"

# A .new.app left by an earlier run that failed: out of /Applications too (moved, never deleted:
# it is not ours to know nothing runs from it).
if [ -e "$NEW" ]; then
  say "moving a leftover $NEW out to $OLD_DIR/leftover.new.app"
  mv "$NEW" "$OLD_DIR/leftover.new.app" || die "cannot move the leftover $NEW out of the way; nothing installed"
fi

say "copying $SRC -> $NEW"
# This run's own copy, never launched: the one thing that may be deleted under /Applications.
drop_new() { rm -rf "$NEW"; }
ditto "$SRC" "$NEW" || { drop_new; die "ditto failed; $DEST untouched"; }
codesign --verify --deep --strict "$NEW" || { drop_new; die "the copy fails codesign --verify; $DEST untouched"; }

had_old=0
if [ -e "$DEST" ]; then
  say "moving the installed bundle out: $DEST -> $OLD"
  mv "$DEST" "$OLD" || { drop_new; die "cannot move $DEST out; it is untouched"; }
  had_old=1
fi

say "renaming $NEW -> $DEST"
if ! mv "$NEW" "$DEST"; then
  if [ "$had_old" = 1 ] && mv "$OLD" "$DEST"; then
    drop_new
    die "the rename failed; the old bundle is back at $DEST, nothing changed"
  fi
  if [ "$had_old" = 0 ]; then
    drop_new
    die "the rename failed; nothing installed"
  fi
  die "the rename failed: no bundle at $DEST now; the new one is at $NEW, the old one at $OLD. Move one of them to $DEST by hand"
fi

# From here the new bundle is in place.
codesign --verify --deep --strict "$DEST" ||
  die "$DEST is the new bundle but fails codesign --verify; the old one is at $OLD (move it back to undo)"

say "updating LaunchServices"
[ "$had_old" = 1 ] && { "$LSREGISTER" -u "$OLD" 2>/dev/null || true; }
"$LSREGISTER" -u "$NEW" 2>/dev/null || true
# The build's own copy under target/ shows up in Spotlight and notification settings otherwise.
[ "$SRC" = "$DEST" ] || { "$LSREGISTER" -u "$SRC" 2>/dev/null || true; }
"$LSREGISTER" -f "$DEST" || say "lsregister -f $DEST failed (the bundle is installed; LaunchServices may show the old version until it rescans)"

say "installed $DEST"
[ "$had_old" = 1 ] && say "the old bundle is at $OLD (outside $APPS); delete it once the new Lite runs"

if [ "$restart" = 0 ]; then
  pid=$(lite_pid)
  [ -z "$pid" ] || say "Lite (pid $pid) still runs the old build: quit and relaunch it, or run install.sh --restart"
  exit 0
fi

# ── Restart ─────────────────────────────────────────────────────────────────

# The terminal may close while Lite quits: keep going, and say where the log is.
trap '' HUP
say "log: $LOG"
pid=$(lite_pid)
if [ -n "$pid" ]; then
  # Lite is an ancestor of this script only in a non-persistent terminal: it ends with Lite.
  p=$$
  while [ -n "$p" ] && [ "$p" -gt 1 ]; do
    [ "$p" = "$pid" ] && { say "warning: this terminal is not persistent; its output ends when Lite quits (see the log)"; break; }
    p=$(ps -p "$p" -o ppid= 2>/dev/null | tr -d ' ')
  done
  say "stopping Lite (pid $pid) with SIGTERM"
  kill -TERM "$pid" 2>/dev/null || die "cannot signal pid $pid"
  waited=0
  while kill -0 "$pid" 2>/dev/null; do
    if [ "$waited" -ge "$((STOP_TIMEOUT * 5))" ]; then
      die "Lite (pid $pid) is still running after ${STOP_TIMEOUT}s; not killing it. Quit it yourself, then: open \"$DEST\""
    fi
    sleep 0.2
    waited=$((waited + 1))
  done
  say "Lite (pid $pid) exited"
else
  say "no running Lite found (lock $LOCK)"
fi

say "starting $DEST"
# LaunchServices sometimes refuses the first launch right after the old process quit (error -600): try again.
"$OPEN" "$DEST" || { sleep 2; "$OPEN" "$DEST"; } || die "\"$OPEN\" failed to start $DEST"
waited=0
while :; do
  new=$(lite_pid)
  if [ -n "$new" ] && [ "$new" != "${pid:-}" ]; then
    say "Lite runs again (pid $new)"
    exit 0
  fi
  if [ "$waited" -ge "$((START_TIMEOUT * 5))" ]; then
    die "no new Lite took the lock $LOCK within ${START_TIMEOUT}s; check whether it started"
  fi
  sleep 0.2
  waited=$((waited + 1))
done
