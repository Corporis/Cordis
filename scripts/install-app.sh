#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"
source scripts/signing.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/install-app.sh [--config debug|release] [--team <TEAMID>]

Build and verify Tether, close running copies, then install and open
/Applications/Tether.app. An upgrade uses the installed app's signing team.
USAGE
}

CONFIG=debug
TEAM="${TETHER_TEAM:-}"
TARGET=/Applications/Tether.app
DETACHED=0
while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG="${2:?--config needs a value}"; shift 2; continue ;;
    --team) TEAM="${2:?--team needs a value}"; shift 2; continue ;;
    --detached) DETACHED=1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
[[ "$CONFIG" == debug || "$CONFIG" == release ]] || { echo "--config must be debug or release" >&2; exit 2; }
LOG="${TMPDIR:-/tmp}/tether-install.log"

say() { echo "install-app: $*"; }
fail() { echo "install-app: $*" >&2; exit 1; }

# `Identifier=…` and `TeamIdentifier=…` of a signed bundle.
signed() { codesign -dv "$1" 2>&1 | grep -E "^$2=" | cut -d= -f2-; }

# LaunchServices identifies GUI instances regardless of the bundle's location.
# ps also sees a development copy invoked directly from its executable.
running() {
  {
    local asn
    for asn in $(lsappinfo find bundleID="$TETHER_BUNDLE_ID"); do
      lsappinfo info -only pid "$asn" | awk '$1 == "pid" && $2 == "=" { print $3 }'
    done
    ps -axo uid=,pid=,comm= | awk -v uid="$UID" -v dev="$ROOT/build/Tether.app/Contents/MacOS/" \
      -v app="$TARGET/Contents/MacOS/" '$1 == uid {
        pid = $2
        sub(/^[[:space:]]*[0-9]+[[:space:]]+[0-9]+[[:space:]]+/, "")
        if ($0 == app "tether-desktop" || $0 == dev "tether-desktop") print pid
      }'
  } | sort -un
}

inside_target() {
  local pid=$$ instances
  instances="$(running)"
  while (( pid > 1 )); do
    grep -Fxq "$pid" <<< "$instances" && return 0
    pid="$(ps -o ppid= -p "$pid" | tr -d ' ')"
  done
  return 1
}

kill_running() {
  local pids
  pids="$(running)"
  [[ -z "$pids" ]] && return 0
  say "killing Tether ($(echo $pids))"
  kill -TERM $pids 2>/dev/null || true
  for _ in {1..25}; do
    [[ -z "$(running)" ]] && return 0
    sleep 0.2
  done
  kill -KILL $(running) 2>/dev/null || true
  for _ in {1..25}; do
    [[ -z "$(running)" ]] && return 0
    sleep 0.2
  done
  fail "Tether is still running; nothing replaced"
}

if [[ $DETACHED -eq 0 ]] && inside_target; then
  # Closing Tether closes this terminal. Finish outside its foreground job.
  TETHER_TEAM="$TEAM" nohup "$ROOT/scripts/install-app.sh" --config "$CONFIG" --detached >"$LOG" 2>&1 </dev/null &
  disown
  say "installing in the background; this terminal will close. Log: $LOG"
  exit 0
fi

lock="${TMPDIR:-/tmp}/tether-install.lock"
shlock -p "$$" -f "$lock" || fail "another install is in progress"
stage=
cleanup() {
  [[ -z "$stage" ]] || rm -rf "$stage"
  rm -f "$lock"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [[ -e "$TARGET" ]]; then
  [[ "$(signed "$TARGET" Identifier)" == "$TETHER_BUNDLE_ID" ]] || fail "unexpected bundle identity at $TARGET"
  installed_team="$(signed "$TARGET" TeamIdentifier)"
  if [[ "$installed_team" != "not set" && -n "$installed_team" ]]; then
    [[ -z "$TEAM" || "$TEAM" == "$installed_team" ]] || fail "installed app uses team $installed_team"
    TEAM="$installed_team"
  fi
fi

stage="$(mktemp -d "/Applications/.tether-install.XXXXXX")"
TETHER_TEAM="$TEAM" "$ROOT/scripts/build-app.sh" --config "$CONFIG" --output-dir "$stage"
ready="$stage/Tether.app"
[[ "$(signed "$ready" Identifier)" == "$TETHER_BUNDLE_ID" ]] || fail "unexpected build identity"
[[ -z "$TEAM" || "$(signed "$ready" TeamIdentifier)" == "$TEAM" ]] || fail "unexpected signing team"

kill_running
# Swap on the same volume so an interrupted upgrade keeps a complete bundle.
python3 - "$ready" "$TARGET" <<'PYTHON'
import ctypes
import os
import sys

ready, target = sys.argv[1:]
if os.path.lexists(target):
    libc = ctypes.CDLL(None, use_errno=True)
    RENAME_SWAP = 2
    if libc.renamex_np(os.fsencode(ready), os.fsencode(target), RENAME_SWAP) != 0:
        raise OSError(ctypes.get_errno(), "could not exchange Tether bundles", target)
else:
    os.rename(ready, target)
PYTHON
open "$TARGET"
say "installed and opened $TARGET"
