#!/usr/bin/env bash
# Tether — single dev + verify launcher (explicit flags only).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

usage() {
  cat <<'EOF'
Usage: ./scripts/tether.sh [options]

Dev launcher and verify harness. Nothing runs unless you pass a flag.

Build:
  --build-app [--config debug|release]       assemble macOS Tether.app with GPUI (default debug)
  --build-desktop [--config debug|release]   alias for --build-app
  --build-ios [--config debug|release] [--device]
                                             assemble the iPhone app, build/Tether-iOS.app:
                                             for the simulator, or with --device and a team
  --install [--config debug|release]         build, close running Tether copies, install in
                                             /Applications and launch the installed app
  --provision                                ask Xcode for this team's profiles

Signing (builds without a team are ad-hoc: they run, but have no iCloud sync):
  --team <TEAMID>         Apple developer team to sign with (or TETHER_TEAM)

Verify / test (each is standalone):
  --fuzz [N]              coverage-guided fuzz, N seconds per target (default 60)
  --record-corpus [names…]  re-record the §12 workloads (all, or just the named ones)
  --check                 cargo clippy --workspace --all-targets -- -D warnings
  --test                  cargo test --workspace

  -h, --help              show this help

Examples:
  ./scripts/tether.sh --build-app
  ./scripts/tether.sh --build-app --config release
  ./scripts/tether.sh --build-app --config release --install
  ./scripts/tether.sh --build-ios
  ./scripts/tether.sh --provision --team ABCDE12345
  ./scripts/tether.sh --fuzz 60
  ./scripts/tether.sh --check
  ./scripts/tether.sh --record-corpus shell vim
EOF
}

DO_BUILD_APP=0
DO_BUILD_IOS=0
IOS_DEVICE=()
DO_INSTALL=0
DO_PROVISION=0
DO_FUZZ=0
DO_RECORD_CORPUS=0
DO_CHECK=0
DO_TEST=0

CONFIG=debug
TEAM="${TETHER_TEAM:-}"
FUZZ_SECONDS=60
CORPUS_NAMES=()

while [[ $# -gt 0 ]]; do
  case "$1" in
    --build-app|--build-desktop) DO_BUILD_APP=1 ;;
    --build-ios) DO_BUILD_IOS=1 ;;
    --device) IOS_DEVICE=(--device) ;;
    --config) CONFIG="${2:?--config needs a value}"; shift ;;
    --provision) DO_PROVISION=1 ;;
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
    -h|--help) usage; exit 0 ;;
    *)
      echo "unknown option: $1" >&2
      usage >&2
      exit 2
      ;;
  esac
  shift
done

if [[ $DO_BUILD_APP -eq 0 && $DO_BUILD_IOS -eq 0 && $DO_INSTALL -eq 0 && $DO_PROVISION -eq 0 && $DO_FUZZ -eq 0 \
  && $DO_RECORD_CORPUS -eq 0 && $DO_CHECK -eq 0 && $DO_TEST -eq 0 ]]; then
  usage
  exit 2
fi

# Profiles before the builds that sign with them.
if [[ $DO_PROVISION -eq 1 ]]; then
  echo "== provision development profiles =="
  TETHER_TEAM="$TEAM" "$ROOT/scripts/provision.sh"
fi

if [[ $DO_INSTALL -eq 1 ]]; then
  TETHER_TEAM="$TEAM" "$ROOT/scripts/install-app.sh" --config "$CONFIG"
elif [[ $DO_BUILD_APP -eq 1 ]]; then
  if [[ "$CONFIG" != debug && "$CONFIG" != release ]]; then
    echo "--config must be debug or release, got: $CONFIG" >&2
    usage >&2
    exit 2
  fi
  echo "== build macOS Tether.app ($CONFIG) =="
  TETHER_TEAM="$TEAM" "$ROOT/scripts/build-app.sh" --config "$CONFIG"
fi

if [[ $DO_BUILD_IOS -eq 1 ]]; then
  echo "== build iPhone Tether-iOS.app ($CONFIG) =="
  TETHER_TEAM="$TEAM" "$ROOT/scripts/build-ios-app.sh" --config "$CONFIG" ${IOS_DEVICE[@]+"${IOS_DEVICE[@]}"}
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

echo "done"
