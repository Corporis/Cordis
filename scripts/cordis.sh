#!/usr/bin/env bash
# Cordis — single dev + verify launcher (explicit flags only).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

usage() {
  cat <<'EOF'
Usage: ./scripts/cordis.sh [options]

Dev launcher and checks. Nothing runs unless you pass a flag.

Build:
  --build-app [--config debug|release]       assemble macOS Cordis.app with GPUI (default debug)
  --build-desktop [--config debug|release]   alias for --build-app
  --build-ios [--config debug|release] [--device]
                                             assemble the iPhone app, build/Cordis-iOS.app:
                                             for the simulator, or with --device and a team
  --install [--config debug|release]         build, close running Cordis copies, install in
                                             /Applications and launch the installed app
                                             (default release: the app in use is optimised)
  --dmg [--notarize <profile>]               a release Cordis.app in a disk image, build/dmg:
                                             signed as --install signs it, or, notarized with
                                             that `notarytool store-credentials` profile,
                                             with the team's Developer ID
  --sandbox                                  with --build-app or --install: the app as the App
                                             Store has it, sandboxed, without a local shell
  --provision                                ask Xcode for this team's profiles
  --archive macos|ios [--upload]             release build, archived and exported for the
                                             App Store (build/archive), or uploaded to it;
                                             needs a team (docs/app-store.md)

Signing (builds without a team are ad-hoc: they run, but have no iCloud sync):
  --team <TEAMID>         Apple developer team to sign with (or CORDIS_TEAM)

Verify / test (each is standalone):
  --fuzz [N]              coverage-guided fuzz, N seconds per target (default 60)
  --record-corpus [names…]  re-record the §12 workloads (all, or just the named ones)
  --check                 cargo clippy --workspace --all-targets -- -D warnings
  --test                  cargo test --workspace
  --snapshot <dir>        draw Settings, the chrome and the inspector off screen to
                          PNGs in <dir>, with tokens.json (sample data, no window); and
                          the workspace at work: workspace-hero-{dark,light}.png,
                          tmux-menu-dark.png, files-dark.png, their terminals drawn
                          by the app's own renderer from sample bytes
  --ansi <file> --ansi-size <cols>x<rows>
                          with --snapshot, draw only <file>'s terminal bytes (as
                          `tmux capture-pane -e -p` writes them) on a <cols>x<rows>
                          screen to <dir>/ansi.png: the app's renderer, dark, at 2x
                          (CORDIS_SNAPSHOT_ANSI, CORDIS_SNAPSHOT_ANSI_SIZE)

  -h, --help              show this help

Examples:
  ./scripts/cordis.sh --build-app
  ./scripts/cordis.sh --build-app --config release
  ./scripts/cordis.sh --build-app --config release --install
  ./scripts/cordis.sh --dmg --team ABCDE12345
  ./scripts/cordis.sh --build-ios
  ./scripts/cordis.sh --provision --team ABCDE12345
  ./scripts/cordis.sh --archive ios --upload --team ABCDE12345
  ./scripts/cordis.sh --fuzz 60
  ./scripts/cordis.sh --check
  ./scripts/cordis.sh --record-corpus shell vim
  ./scripts/cordis.sh --snapshot build/snapshot
  ./scripts/cordis.sh --snapshot build/snapshot --ansi pane.ansi --ansi-size 32x40
EOF
}

DO_BUILD_APP=0
DO_BUILD_IOS=0
IOS_DEVICE=()
DO_INSTALL=0
DO_DMG=0
NOTARIZE=()
SANDBOX=()
DO_PROVISION=0
ARCHIVE_PLATFORM=""
ARCHIVE_UPLOAD=()
DO_FUZZ=0
DO_RECORD_CORPUS=0
DO_CHECK=0
DO_TEST=0
SNAPSHOT_DIR=""
ANSI_FILE=""
ANSI_SIZE=""

# Unset until a flag names it: a build defaults to debug, an install to release.
CONFIG=""
TEAM="${CORDIS_TEAM:-}"
FUZZ_SECONDS=60
CORPUS_NAMES=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --build-app|--build-desktop) DO_BUILD_APP=1 ;;
    --build-ios) DO_BUILD_IOS=1 ;;
    --device) IOS_DEVICE=(--device) ;;
    --config) CONFIG="${2:?--config needs a value}"; shift ;;
    --dmg) DO_DMG=1 ;;
    --notarize) NOTARIZE=(--notarize "${2:?--notarize needs a profile}"); shift ;;
    --sandbox) SANDBOX=(--sandbox) ;;
    --provision) DO_PROVISION=1 ;;
    --archive) ARCHIVE_PLATFORM="${2:?--archive needs macos or ios}"; shift ;;
    --upload) ARCHIVE_UPLOAD=(--upload) ;;
    --install) DO_INSTALL=1 ;;
    --team)
      [[ -n "${2:-}" ]] || { echo "--team needs a value" >&2; usage >&2; exit 2; }
      TEAM="$2"
      shift
      ;;
    --fuzz)
      DO_FUZZ=1
      if [[ "${2:-}" =~ ^[0-9]+$ ]]; then
        FUZZ_SECONDS="$2"
        shift
      fi
      ;;
    --record-corpus)
      DO_RECORD_CORPUS=1
      # Workload names are positional, never flags: consume them until the
      # next option so `--record-corpus shell vim` reaches the recorder.
      while [[ $# -gt 1 && "$2" != -* ]]; do
        CORPUS_NAMES+=("$2")
        shift
      done
      ;;
    --check) DO_CHECK=1 ;;
    --test) DO_TEST=1 ;;
    --snapshot)
      [[ -n "${2:-}" ]] || { echo "--snapshot needs a directory" >&2; usage >&2; exit 2; }
      SNAPSHOT_DIR="$2"
      shift
      ;;
    --ansi)
      [[ -n "${2:-}" ]] || { echo "--ansi needs a file" >&2; usage >&2; exit 2; }
      ANSI_FILE="$2"
      shift
      ;;
    --ansi-size)
      [[ "${2:-}" =~ ^[0-9]+x[0-9]+$ ]] || { echo "--ansi-size needs <cols>x<rows>" >&2; usage >&2; exit 2; }
      ANSI_SIZE="$2"
      shift
      ;;
    -h|--help) usage; exit 0 ;;
    *)
      echo "unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

if [[ $DO_BUILD_APP -eq 0 && $DO_BUILD_IOS -eq 0 && $DO_INSTALL -eq 0 && $DO_DMG -eq 0 && $DO_PROVISION -eq 0 && $DO_FUZZ -eq 0 \
  && $DO_RECORD_CORPUS -eq 0 && $DO_CHECK -eq 0 && $DO_TEST -eq 0 && -z "$SNAPSHOT_DIR" \
  && -z "$ARCHIVE_PLATFORM" ]]; then
  usage
  exit 2
fi

# Profiles before the builds that sign with them.
if [[ $DO_PROVISION -eq 1 ]]; then
  echo "== provision development profiles =="
  CORDIS_TEAM="$TEAM" "$ROOT/scripts/provision.sh"
fi

if [[ $DO_INSTALL -eq 1 ]]; then
  CORDIS_TEAM="$TEAM" "$ROOT/scripts/install-app.sh" --config "${CONFIG:-release}" ${SANDBOX[@]+"${SANDBOX[@]}"}
elif [[ $DO_BUILD_APP -eq 1 ]]; then
  CONFIG="${CONFIG:-debug}"
  if [[ "$CONFIG" != debug && "$CONFIG" != release ]]; then
    echo "--config must be debug or release, got: $CONFIG" >&2
    usage >&2
    exit 2
  fi
  echo "== build macOS Cordis.app ($CONFIG) =="
  CORDIS_TEAM="$TEAM" "$ROOT/scripts/build-app.sh" --config "$CONFIG" ${SANDBOX[@]+"${SANDBOX[@]}"}
fi

if [[ $DO_DMG -eq 1 ]]; then
  echo "== disk image =="
  CORDIS_TEAM="$TEAM" "$ROOT/scripts/package-dmg.sh" ${NOTARIZE[@]+"${NOTARIZE[@]}"}
fi

if [[ $DO_BUILD_IOS -eq 1 ]]; then
  CONFIG="${CONFIG:-debug}"
  echo "== build iPhone Cordis-iOS.app ($CONFIG) =="
  CORDIS_TEAM="$TEAM" "$ROOT/scripts/build-ios-app.sh" --config "$CONFIG" ${IOS_DEVICE[@]+"${IOS_DEVICE[@]}"}
fi

if [[ -n "$ARCHIVE_PLATFORM" ]]; then
  echo "== App Store archive ($ARCHIVE_PLATFORM) =="
  CORDIS_TEAM="$TEAM" "$ROOT/scripts/archive.sh" --platform "$ARCHIVE_PLATFORM" ${ARCHIVE_UPLOAD[@]+"${ARCHIVE_UPLOAD[@]}"}
fi

if [[ $DO_FUZZ -eq 1 ]]; then
  echo "== fuzz ($FUZZ_SECONDS s per target) =="
  "$ROOT/scripts/fuzz-targets.sh" --seconds "$FUZZ_SECONDS"
fi

if [[ $DO_RECORD_CORPUS -eq 1 ]]; then
  echo "== record §12 corpus =="
  "$ROOT/scripts/record-corpus.py" ${CORPUS_NAMES[@]+"${CORPUS_NAMES[@]}"}
fi

if [[ $DO_CHECK -eq 1 ]]; then
  echo "== cargo clippy =="
  cargo clippy --workspace --all-targets -- -D warnings
fi

if [[ $DO_TEST -eq 1 ]]; then
  echo "== cargo test =="
  cargo test --workspace
fi

if [[ -n "$ANSI_FILE$ANSI_SIZE" ]]; then
  [[ -n "$SNAPSHOT_DIR" && -n "$ANSI_FILE" && -n "$ANSI_SIZE" ]] \
    || { echo "--ansi needs --ansi-size and --snapshot <dir>" >&2; usage >&2; exit 2; }
  [[ -f "$ANSI_FILE" ]] || { echo "--ansi: no file $ANSI_FILE" >&2; exit 2; }
  export CORDIS_SNAPSHOT_ANSI="$(cd "$(dirname "$ANSI_FILE")" && pwd)/$(basename "$ANSI_FILE")"
  export CORDIS_SNAPSHOT_ANSI_SIZE="$ANSI_SIZE"
fi

if [[ -n "$SNAPSHOT_DIR" ]]; then
  echo "== snapshot to $SNAPSHOT_DIR =="
  mkdir -p "$SNAPSHOT_DIR"
  CORDIS_SNAPSHOT_DIR="$(cd "$SNAPSHOT_DIR" && pwd)" cargo run -q -p cordis-desktop --features snapshot
fi

echo "done"
