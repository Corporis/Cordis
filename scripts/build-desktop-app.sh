#!/usr/bin/env bash
# Assembles the GPUI host (desktop/, Decisions/0022) into a Mac bundle.
#
# The bundle is what lets it read the Mac app's keychain: the saved
# passwords, keys and one-time-code seeds live in the data-protection
# keychain under the app's application identifier, and only a binary signed
# by the same team, as the same application, is let in. So a team build
# signs as Tether itself, with the Mac app's profile; it is the identifier
# this host keeps when it replaces that app (P7). Without a team the bundle
# is ad-hoc: it runs, and finds no saved secret.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/build-desktop-app.sh [--config debug|release] [--team <TEAMID>]

Build tether-desktop with its GUI into "build/Tether GPUI.app".

Options:
  --config debug|release   cargo profile (default: debug)
  --team <TEAMID>          sign as Tether with this team's development profile,
                           so the keychain items the Mac app saved are readable
                           (or TETHER_TEAM; default: ad-hoc, no saved secrets)
  -h, --help               show this help
USAGE
}

CONFIG=debug
TEAM="${TETHER_TEAM:-}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --config) CONFIG="${2:?--config needs a value}"; shift 2; continue ;;
    --team) TEAM="${2:?--team needs a value}"; shift 2; continue ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ "$CONFIG" == debug || "$CONFIG" == release ]] || { echo "--config must be debug or release" >&2; exit 2; }

APP="build/Tether GPUI.app"
flags=(-p tether-desktop --features gui)
[[ "$CONFIG" == release ]] && flags+=(--release)
cargo build "${flags[@]}"
binary="target/$CONFIG/tether-desktop"

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp "$binary" "$APP/Contents/MacOS/tether-desktop"

partial=$(mktemp)
xcrun actool app/Assets.xcassets \
  --compile "$APP/Contents/Resources" \
  --platform macosx \
  --minimum-deployment-target 26.0 \
  --app-icon AppIcon \
  --output-partial-info-plist "$partial" \
  --notices --warnings >/dev/null
rm -f "$partial"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Tether GPUI</string>
    <key>CFBundleDisplayName</key><string>Tether GPUI</string>
    <key>CFBundleIdentifier</key><string>$TETHER_BUNDLE_ID</string>
    <key>CFBundleExecutable</key><string>tether-desktop</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIconName</key><string>AppIcon</string>
    <key>LSMinimumSystemVersion</key><string>26.0</string>
    <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST

if [[ -n "$TEAM" ]]; then
  profile=$(signing_profile macos "$TEAM")
  identity=$(signing_identity "$profile")
  entitlements=$(mktemp)
  # The application identifier is the keychain's default access group; the
  # data-protection keychain finds the Mac app's items under it.
  cat >"$entitlements" <<ENTITLEMENTS
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.application-identifier</key><string>$TEAM.$TETHER_BUNDLE_ID</string>
    <key>com.apple.developer.team-identifier</key><string>$TEAM</string>
    <key>keychain-access-groups</key>
    <array><string>$TEAM.$TETHER_BUNDLE_ID</string></array>
    <key>com.apple.security.get-task-allow</key><true/>
</dict>
</plist>
ENTITLEMENTS
  cp "$profile" "$APP/Contents/embedded.provisionprofile"
  codesign --force --sign "$identity" --entitlements "$entitlements" "$APP"
  rm -f "$entitlements"
else
  codesign --force --sign - "$APP"
fi

echo "wrote $APP"
