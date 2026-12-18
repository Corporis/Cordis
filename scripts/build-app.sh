#!/usr/bin/env bash
# Assemble the GPUI workspace and Apple services under the existing Cordis
# application identity. A team build keeps access to its Keychain and iCloud.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh
source scripts/bundle.sh
source scripts/credential-provider.sh
source scripts/file-provider.sh
source scripts/services-intents.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/build-app.sh [--config debug|release] [--team <TEAMID>] [--output-dir <dir>]

Assemble the GPUI macOS app into build/Cordis.app.

Options:
  --output-dir <dir>       directory for the assembled Cordis.app (default: build)
  --config debug|release   cargo profile (default: debug)
  --team <TEAMID>          sign as Cordis with this team's development profile,
                           so the keychain items saved before are readable
                           (or CORDIS_TEAM; default: ad-hoc, no saved secrets)
  -h, --help               show this help
USAGE
}

CONFIG=debug
output_dir=build
TEAM="${CORDIS_TEAM:-}"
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
output_dir="$(cd "$output_dir" && pwd -P)"
destination="$output_dir/Cordis.app"
flags=(--locked -p cordis-desktop)
[[ "$CONFIG" == release ]] && flags+=(--release)
cargo build "${flags[@]}"
binary="${CARGO_TARGET_DIR:-target}/$CONFIG/cordis-desktop"
# The askpass relay `ssh` starts, its own executable (cordis-askpass.rs).
helper_flags=(--locked -p cordis-desktop-core --bin cordis-askpass)
[[ "$CONFIG" == release ]] && helper_flags+=(--release)
cargo build "${helper_flags[@]}"
helper_binary="${CARGO_TARGET_DIR:-target}/$CONFIG/cordis-askpass"

# The Apple services (`apple/`): a Swift library the binary loads.
swift_args=(--package-path apple --scratch-path build/desktop-services -c "$CONFIG")
if [[ "$CONFIG" == release ]]; then
  # Export only the C ABI and discard what it cannot reach.
  swift_args+=(-debug-info-format none -Xlinker -dead_strip
    -Xlinker -exported_symbol -Xlinker _cordis_desktop_services_v1
    -Xlinker -exported_symbol -Xlinker _cordis_desktop_menu_bar_icon_v1)
fi
swift build "${swift_args[@]}" --product CordisDesktopServices
services="$(swift build "${swift_args[@]}" --show-bin-path)/libCordisDesktopServices.dylib"

# Assemble and verify before replacing an existing build.
stage=$(mktemp -d "$output_dir/.cordis-app.XXXXXX")
APP="$stage/Cordis.app"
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
cp "$binary" "$APP/Contents/MacOS/cordis-desktop"
helper="$APP/Contents/MacOS/cordis-askpass"
cp "$helper_binary" "$helper"
helper_entitlements="$stage/helper.entitlements"
mac_helper_entitlements "$helper_entitlements"
embedded_services="$APP/Contents/Frameworks/libCordisDesktopServices.dylib"
cp "$services" "$embedded_services"
if [[ "$CONFIG" == release ]]; then
  xcrun strip -S -x "$embedded_services"
fi
if ! xcrun nm -gU "$embedded_services" |
    awk '
      $NF == "_cordis_desktop_services_v1" { services = 1 }
      $NF == "_cordis_desktop_menu_bar_icon_v1" { icon = 1 }
      END { exit !(services && icon) }'; then
  echo "The Apple services library is missing a v1 entry point." >&2
  exit 1
fi

embed_services_intents macOS macosx arm64-apple-macos26.0 "$APP/Contents/Resources"

# The licence of the font the renderer compiles in (Symbols Nerd Font Mono:
# MIT, and its icon sets' CC BY 4.0 and OFL), which travel with the binary.
cp crates/cordis-render/fonts/SymbolsNerdFontMono-LICENSE.md "$APP/Contents/Resources/"

# The web packages the app ships (`desktop/bundled-plugins`): installed or
# brought up to date at launch. One whose folder is not checked out is left
# out, and said.
while IFS= read -r package; do
  [[ -z "$package" || "$package" == \#* ]] && continue
  if [[ ! -f "$package/manifest.json" ]]; then
    echo "build-app: bundled plugin $package is not here; the app ships without it" >&2
    continue
  fi
  id=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["id"])' "$package/manifest.json")
  mkdir -p "$APP/Contents/Resources/Plugins"
  rsync -a --exclude '.*' "$package/" "$APP/Contents/Resources/Plugins/$id/"
  echo "build-app: bundled plugin $id from $package"
done < desktop/bundled-plugins

partial="$stage/asset-info.plist"
xcrun actool "$PWD/apple/Assets.xcassets" "$PWD/apple/AppIcon.icon" \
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
    <key>CFBundleName</key><string>Cordis</string>
    <key>CFBundleDisplayName</key><string>Cordis</string>
    <key>CFBundleIdentifier</key><string>$CORDIS_BUNDLE_ID</string>
    <key>CFBundleExecutable</key><string>cordis-desktop</string>
    <key>CFBundlePackageType</key><string>APPL</string>
$(bundle_version_keys)
$(toolchain_keys macosx)
$(export_compliance_keys)
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSApplicationCategoryType</key><string>public.app-category.developer-tools</string>
    <key>CFBundleIconFile</key><string>AppIcon</string>
    <key>CFBundleIconName</key><string>AppIcon</string>
    <key>LSMinimumSystemVersion</key><string>26.0</string>
    <key>NSPrincipalClass</key><string>NSApplication</string>
    <key>NSHighResolutionCapable</key><true/>
    <!-- ssh:// links open the host they name, or a new one filled in. -->
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>$CORDIS_BUNDLE_ID.ssh</string>
            <key>CFBundleURLSchemes</key><array><string>cordis</string><string>ssh</string></array>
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
        <string>Roy-Kid.Cordis.terminal</string>
    </array>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Cordis connects to SSH servers on this network, and serves the terminal in front to your other devices.</string>
</dict>
</plist>
PLIST

write_privacy_manifest "$APP/Contents/Resources"
# What an earlier, unsandboxed Cordis kept outside the container, moved in
# by the system on the first sandboxed launch (Decisions/0038).
cat > "$APP/Contents/Resources/container-migration.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Move</key>
    <array>
        <string>${ApplicationSupport}/Cordis</string>
        <string>${Library}/Preferences/Roy-Kid.Cordis.plist</string>
        <string>${Home}/.cache/cordis</string>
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
    -c "Add :keychain-access-groups:0 string $TEAM.$CORDIS_BUNDLE_ID" "$entitlements"
  profile_plist="$stage/profile.plist"
  if security cms -D -i "$profile" >"$profile_plist" 2>/dev/null \
      && push=$(/usr/libexec/PlistBuddy -c 'Print :Entitlements:com.apple.developer.aps-environment' "$profile_plist" 2>/dev/null); then
    /usr/libexec/PlistBuddy -c "Add :com.apple.developer.aps-environment string $push" "$entitlements"
  fi
  cp "$profile" "$APP/Contents/embedded.provisionprofile"
  codesign --force --sign "$identity" "$embedded_services"
  codesign --force --sign "$identity" --entitlements "$helper_entitlements" "$helper"
  codesign --force --sign "$identity" --entitlements "$entitlements" "$APP"
else
  # No team, no keychain and no iCloud; still the same sandbox.
  entitlements="$stage/entitlements.plist"
  cat > "$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
$(mac_sandbox_entitlements "$CORDIS_BUNDLE_ID")
</dict>
</plist>
PLIST
  codesign --force --sign - "$embedded_services"
  codesign --force --sign - --entitlements "$helper_entitlements" "$helper"
  codesign --force --sign - --entitlements "$entitlements" "$APP"
fi

plutil -lint "$APP/Contents/Info.plist"
test -s "$APP/Contents/Resources/AppIcon.icns"
test -s "$APP/Contents/Resources/Assets.car"
test -s "$APP/Contents/Resources/SymbolsNerdFontMono-LICENSE.md"
codesign --verify --deep --strict "$APP"

if [[ -e "$destination" || -L "$destination" ]]; then
  mv "$destination" "$previous"
fi
mv "$APP" "$destination"
echo "wrote $destination"
