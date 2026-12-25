#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
ROOT="$PWD"
source scripts/signing.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/install-app.sh [--config debug|release] [--team <TEAMID>] [--sandbox]

Build and verify Cordis, close running copies, then install and open
/Applications/Cordis.app. An upgrade uses the installed app's signing team.
The default is a release build: the app in /Applications is the one in use,
and an unoptimised GPUI, text shaper and renderer make every frame several
times dearer. It is not sandboxed, so its terminals are this Mac's own shell;
--sandbox installs the app as the App Store has it.
USAGE
}

CONFIG=release
TEAM="${CORDIS_TEAM:-}"
TARGET=/Applications/Cordis.app
DETACHED=0
SANDBOX=()
while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG="${2:?--config needs a value}"; shift 2; continue ;;
    --team) TEAM="${2:?--team needs a value}"; shift 2; continue ;;
    --detached) DETACHED=1 ;;
    --sandbox) SANDBOX=(--sandbox) ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
  shift
done
[[ "$CONFIG" == debug || "$CONFIG" == release ]] || { echo "--config must be debug or release" >&2; exit 2; }
LOG="${TMPDIR:-/tmp}/cordis-install.log"

say() { echo "install-app: $*"; }
fail() { echo "install-app: $*" >&2; exit 1; }

# `Identifier=…` and `TeamIdentifier=…` of a signed bundle.
signed() { codesign -dv "$1" 2>&1 | grep -E "^$2=" | cut -d= -f2-; }

# LaunchServices identifies GUI instances regardless of the bundle's location.
# ps also sees a development copy invoked directly from its executable.
running() {
  {
    local asn
    for asn in $(lsappinfo find bundleID="$CORDIS_BUNDLE_ID"); do
      lsappinfo info -only pid "$asn" | awk '$1 == "pid" && $2 == "=" { print $3 }'
    done
    ps -axo uid=,pid=,comm= | awk -v uid="$UID" -v dev="$ROOT/build/Cordis.app/Contents/MacOS/" \
      -v app="$TARGET/Contents/MacOS/" '$1 == uid {
        pid = $2
        sub(/^[[:space:]]*[0-9]+[[:space:]]+[0-9]+[[:space:]]+/, "")
        if ($0 == app "cordis-desktop" || $0 == dev "cordis-desktop") print pid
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
  say "killing Cordis ($(echo $pids))"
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
  fail "Cordis is still running; nothing replaced"
}

if [[ $DETACHED -eq 0 ]] && inside_target; then
  # Closing Cordis closes this terminal. Finish outside its foreground job.
  CORDIS_TEAM="$TEAM" nohup "$ROOT/scripts/install-app.sh" --config "$CONFIG" ${SANDBOX[@]+"${SANDBOX[@]}"} --detached >"$LOG" 2>&1 </dev/null &
  disown
  say "installing in the background; this terminal will close. Log: $LOG"
  exit 0
fi

lock="${TMPDIR:-/tmp}/cordis-install.lock"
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
  [[ "$(signed "$TARGET" Identifier)" == "$CORDIS_BUNDLE_ID" ]] || fail "unexpected bundle identity at $TARGET"
  installed_team="$(signed "$TARGET" TeamIdentifier)"
  if [[ "$installed_team" != "not set" && -n "$installed_team" ]]; then
    [[ -z "$TEAM" || "$TEAM" == "$installed_team" ]] || fail "installed app uses team $installed_team"
    TEAM="$installed_team"
  fi
fi

stage="$(mktemp -d "/Applications/.cordis-install.XXXXXX")"
CORDIS_TEAM="$TEAM" "$ROOT/scripts/build-app.sh" --config "$CONFIG" \
  ${SANDBOX[@]+"${SANDBOX[@]}"} --output-dir "$stage"
ready="$stage/Cordis.app"
[[ "$(signed "$ready" Identifier)" == "$CORDIS_BUNDLE_ID" ]] || fail "unexpected build identity"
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
        raise OSError(ctypes.get_errno(), "could not exchange Cordis bundles", target)
else:
    os.rename(ready, target)
PYTHON
open "$TARGET"
say "installed and opened $TARGET"
