#!/usr/bin/env bash
# Assemble the GPUI workspace and Apple services under the existing Tether
# application identity. A team build keeps access to its Keychain and iCloud.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh
source scripts/credential-provider.sh
source scripts/file-provider.sh
source scripts/services-intents.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/build-app.sh [--config debug|release] [--team <TEAMID>] [--output-dir <dir>]

Assemble the GPUI macOS app into build/Tether.app.

Options:
  --output-dir <dir>       directory for the assembled Tether.app (default: build)
  --config debug|release   cargo profile (default: debug)
  --team <TEAMID>          sign as Tether with this team's development profile,
                           so the keychain items saved before are readable
                           (or TETHER_TEAM; default: ad-hoc, no saved secrets)
  -h, --help               show this help
USAGE
}

CONFIG=debug
output_dir=build
TEAM="${TETHER_TEAM:-}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --output-dir) output_dir="${2:?--output-dir needs a directory}"; shift 2; continue ;;
    --config) CONFIG="${2:?--config needs a value}"; shift 2; continue ;;
    --team) TEAM="${2:?--team needs a value}"; shift 2; continue ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ "$CONFIG" == debug || "$CONFIG" == release ]] || { echo "--config must be debug or release" >&2; exit 2; }

mkdir -p "$output_dir"
destination="$output_dir/Tether.app"
flags=(--locked -p tether-desktop)
[[ "$CONFIG" == release ]] && flags+=(--release)
cargo build "${flags[@]}"
binary="${CARGO_TARGET_DIR:-target}/$CONFIG/tether-desktop"

# The Apple services (`apple/`): a Swift library the binary loads.
swift_args=(--package-path apple --scratch-path build/desktop-services -c "$CONFIG")
if [[ "$CONFIG" == release ]]; then
  # Export only the C ABI and discard what it cannot reach.
  swift_args+=(-debug-info-format none -Xlinker -dead_strip
    -Xlinker -exported_symbol -Xlinker _tether_desktop_services_v1
    -Xlinker -exported_symbol -Xlinker _tether_desktop_menu_bar_icon_v1)
fi
swift build "${swift_args[@]}" --product TetherDesktopServices
services="$(swift build "${swift_args[@]}" --show-bin-path)/libTetherDesktopServices.dylib"

# Assemble and verify before replacing an existing build.
stage=$(mktemp -d "$output_dir/.tether-app.XXXXXX")
APP="$stage/Tether.app"
previous="$stage/Previous.app"
cleanup() {
  if [[ -e "$previous" || -L "$previous" ]] && [[ ! -e "$destination" && ! -L "$destination" ]]; then
    if ! mv "$previous" "$destination"; then
      echo "Previous bundle kept at $previous" >&2
      return
    fi
  fi
  rm -rf "$stage"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$APP/Contents/Frameworks"
cp "$binary" "$APP/Contents/MacOS/tether-desktop"
embedded_services="$APP/Contents/Frameworks/libTetherDesktopServices.dylib"
cp "$services" "$embedded_services"
if [[ "$CONFIG" == release ]]; then
  xcrun strip -S -x "$embedded_services"
fi
if ! xcrun nm -gU "$embedded_services" |
    awk '
      $NF == "_tether_desktop_services_v1" { services = 1 }
      $NF == "_tether_desktop_menu_bar_icon_v1" { icon = 1 }
      END { exit !(services && icon) }'; then
  echo "The Apple services library is missing a v1 entry point." >&2
  exit 1
fi

embed_services_intents macOS macosx arm64-apple-macos26.0 "$APP/Contents/Resources"

partial="$stage/asset-info.plist"
xcrun actool apple/Assets.xcassets \
  --compile "$APP/Contents/Resources" \
  --platform macosx \
  --minimum-deployment-target 26.0 \
  --app-icon AppIcon \
  --output-partial-info-plist "$partial" \
  --notices --warnings

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>Tether</string>
    <key>CFBundleDisplayName</key><string>Tether</string>
    <key>CFBundleIdentifier</key><string>$TETHER_BUNDLE_ID</string>
    <key>CFBundleExecutable</key><string>tether-desktop</string>
    <key>CFBundlePackageType</key><string>APPL</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIconName</key><string>AppIcon</string>
    <key>LSMinimumSystemVersion</key><string>26.0</string>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>NSHighResolutionCapable</key><true/>
    <!-- ssh:// links open the host they name, or a new one filled in. -->
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>$TETHER_BUNDLE_ID.ssh</string>
            <key>CFBundleURLSchemes</key><array><string>tether</string><string>ssh</string></array>
        </dict>
    </array>
    <!-- A password manager's export arrives as this activity (CredentialImport).
         The documentation names it ASCredentialExchangeActivityType; the
         constant's value is ASCredentialExchangeActivity. Both are declared. -->
    <key>NSUserActivityTypes</key>
    <array>
        <string>ASCredentialExchangeActivity</string>
        <string>ASCredentialExchangeActivityType</string>
        <!-- A terminal on a Mac, continued on another device (Handoff,
             desktop/core/src/handoff.rs ACTIVITY). -->
        <string>Roy-Kid.Tether.terminal</string>
    </array>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Tether connects to SSH servers on this network, and serves the terminal in front to your other devices.</string>
    <key>NSAppleEventsUsageDescription</key>
    <string>Tether selects a Terminal window when you jump to a job running there.</string>
    <!-- Preserve the type used by TetherPluginKit's DroppedPath. -->
    <key>UTExportedTypeDeclarations</key>
    <array>
        <dict>
            <key>UTTypeIdentifier</key><string>dev.tether.app.dropped-path</string>
            <key>UTTypeDescription</key><string>Dragged Path</string>
            <key>UTTypeConformsTo</key><array><string>public.data</string></array>
        </dict>
    </array>
</dict>
</plist>
PLIST

if [[ -n "$TEAM" ]]; then
  autofill=
  if profile=$(embed_credential_provider macos "$APP" "$TEAM"); then
    autofill=autofill
  else
    profile=$(signing_profile macos "$TEAM")
    echo "No credential provider profile for $TEAM. Credential Exchange requires that profile." >&2
  fi
  embed_file_provider macos "$APP" "$TEAM" \
    || echo "No File Provider profile for $TEAM. Hosts in Finder require that profile." >&2
  identity=$(signing_identity "$profile")
  entitlements="$stage/entitlements.plist"
  signing_entitlements macos "$TEAM" "$entitlements" $autofill
  /usr/libexec/PlistBuddy -c 'Add :keychain-access-groups array' \
    -c "Add :keychain-access-groups:0 string $TEAM.$TETHER_BUNDLE_ID" "$entitlements"
  profile_plist="$stage/profile.plist"
  if security cms -D -i "$profile" >"$profile_plist" 2>/dev/null \
      && push=$(/usr/libexec/PlistBuddy -c 'Print :Entitlements:com.apple.developer.aps-environment' "$profile_plist" 2>/dev/null); then
    /usr/libexec/PlistBuddy -c "Add :com.apple.developer.aps-environment string $push" "$entitlements"
  fi
  cp "$profile" "$APP/Contents/embedded.provisionprofile"
  codesign --force --sign "$identity" "$embedded_services"
  codesign --force --sign "$identity" --entitlements "$entitlements" "$APP"
else
  codesign --force --sign - "$embedded_services"
  codesign --force --sign - "$APP"
fi

plutil -lint "$APP/Contents/Info.plist"
test -s "$APP/Contents/Resources/AppIcon.icns"
test -s "$APP/Contents/Resources/Assets.car"
codesign --verify --deep --strict "$APP"

if [[ -e "$destination" || -L "$destination" ]]; then
  mv "$destination" "$previous"
fi
mv "$APP" "$destination"
echo "wrote $destination"
