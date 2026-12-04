#!/usr/bin/env bash
# Assemble the GPUI workspace as an iPhone app: the same `tether-desktop`
# binary the Mac runs, in a flat iOS bundle with its icon and Info.plist.
# The phone layout is the app's own (`tether_ui::phone`); nothing here draws.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh
source scripts/credential-provider.sh
source scripts/live-activity.sh
source scripts/app-intents.sh
source scripts/services-intents.sh
source scripts/file-provider.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/build-ios-app.sh [--config debug|release] [--device --team <TEAMID>] [--output-dir <dir>]

Assemble the GPUI iPhone app into build/Tether-iOS.app.

Options:
  --output-dir <dir>       directory for the assembled bundle (default: build)
  --config debug|release   cargo profile (default: debug)
  --device                 build for an iPhone rather than the simulator;
                           needs --team (or TETHER_TEAM) and its iOS profile
  --team <TEAMID>          the team whose development profile signs a device build
  -h, --help               show this help

A simulator build is signed ad hoc, with the keychain's entitlements linked
into the binary, which is how the simulator reads them.
USAGE
}

CONFIG=debug
output_dir=build
TEAM="${TETHER_TEAM:-}"
DEVICE=
while [[ $# -gt 0 ]]; do
  case "$1" in
    --output-dir) output_dir="${2:?--output-dir needs a directory}"; shift 2; continue ;;
    --config) CONFIG="${2:?--config needs a value}"; shift 2; continue ;;
    --team) TEAM="${2:?--team needs a value}"; shift 2; continue ;;
    --device) DEVICE=1; shift; continue ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ "$CONFIG" == debug || "$CONFIG" == release ]] || { echo "--config must be debug or release" >&2; exit 2; }
[[ -z "$DEVICE" || -n "$TEAM" ]] || { echo "--device needs --team (or TETHER_TEAM)" >&2; exit 2; }

# The same floor as the Mac (LSMinimumSystemVersion in build-app.sh).
MINIMUM=26.0
if [[ -n "$DEVICE" ]]; then
  target=aarch64-apple-ios
  platform=iphoneos
  swift_triple="arm64-apple-ios$MINIMUM"
  prefix="$TEAM"
else
  target=aarch64-apple-ios-sim
  platform=iphonesimulator
  swift_triple="arm64-apple-ios$MINIMUM-simulator"
  prefix=SIMULATOR
fi

mkdir -p "$output_dir"
stage=$(mktemp -d "$output_dir/.tether-ios.XXXXXX")
trap 'rm -rf "$stage"' EXIT
APP="$stage/Tether.app"
mkdir -p "$APP"

# What the keychain checks: the app's identifier and its one access group.
entitlements="$stage/entitlements.plist"
if [[ -n "$DEVICE" ]]; then
  # The credential provider that offers Tether to a password manager's
  # export, when the team has its profile; the app's then grants AutoFill.
  autofill=
  if profile=$(embed_credential_provider ios "$APP" "$TEAM"); then
    autofill=autofill
  else
    profile=$(signing_profile ios "$TEAM")
    echo "No credential provider profile for $TEAM. Credential Exchange requires that profile." >&2
  fi
  signing_entitlements ios "$TEAM" "$entitlements" $autofill
  # CloudKit's change notifications, when the profile carries them.
  profile_plist="$stage/profile.plist"
  if security cms -D -i "$profile" >"$profile_plist" 2>/dev/null \
      && push=$(/usr/libexec/PlistBuddy -c 'Print :Entitlements:aps-environment' "$profile_plist" 2>/dev/null); then
    /usr/libexec/PlistBuddy -c "Add :aps-environment string $push" "$entitlements"
  fi
else
  cat >"$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>application-identifier</key><string>$prefix.$TETHER_BUNDLE_ID</string>
</dict>
</plist>
PLIST
fi
/usr/libexec/PlistBuddy -c 'Add :keychain-access-groups array' \
  -c "Add :keychain-access-groups:0 string $prefix.$TETHER_BUNDLE_ID" "$entitlements"

flags=(--locked -p tether-desktop --bin tether-desktop --target "$target")
[[ "$CONFIG" == release ]] && flags+=(--release)
link=()
# The simulator has no signature to read entitlements from: they are a
# section of the binary, and signing them in instead stops it launching.
[[ -n "$DEVICE" ]] || link=(-- -C "link-arg=-Wl,-sectcreate,__TEXT,__entitlements,$entitlements")
IPHONEOS_DEPLOYMENT_TARGET="$MINIMUM" cargo rustc "${flags[@]}" ${link[@]+"${link[@]}"}
cp "${CARGO_TARGET_DIR:-target}/$target/$CONFIG/tether-desktop" "$APP/tether-desktop"

# The Apple services (`apple/`): the same Swift library the Mac loads, built
# for this platform, in the flat bundle's Frameworks.
swift_args=(--package-path apple --scratch-path "build/desktop-services-$platform" -c "$CONFIG"
  --triple "$swift_triple" --sdk "$(xcrun --sdk "$platform" --show-sdk-path)")
if [[ "$CONFIG" == release ]]; then
  swift_args+=(-debug-info-format none -Xlinker -dead_strip
    -Xlinker -exported_symbol -Xlinker _tether_desktop_services_v1)
fi
swift build "${swift_args[@]}" --product TetherDesktopServices
services="$(swift build "${swift_args[@]}" --show-bin-path)/libTetherDesktopServices.dylib"
mkdir -p "$APP/Frameworks"
cp "$services" "$APP/Frameworks/libTetherDesktopServices.dylib"
xcrun nm -gU "$APP/Frameworks/libTetherDesktopServices.dylib" | grep -q " _tether_desktop_services_v1$" \
  || { echo "The Apple services library is missing its v1 entry point." >&2; exit 1; }

partial="$stage/asset-info.plist"
xcrun actool apple/Assets.xcassets \
  --compile "$APP" \
  --platform "$platform" \
  --minimum-deployment-target "$MINIMUM" \
  --app-icon AppIcon \
  --target-device iphone \
  --output-partial-info-plist "$partial" \
  --notices --warnings

# A flat bundle: iOS keeps the executable at the top. Only what this app
# does is declared — GPUI's scene delegate, its orientations, its icon, the
# background audio that keeps a live session.
cat > "$APP/Info.plist" <<PLIST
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
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSRequiresIPhoneOS</key><true/>
    <key>MinimumOSVersion</key><string>$MINIMUM</string>
    <key>UIDeviceFamily</key><array><integer>1</integer></array>
    <key>UILaunchScreen</key><dict/>
    <!-- Audio keeps the process scheduled while an SSH session is live, so
         leaving the app or locking the phone does not drop it. The
         keep-alive (platform/ios_keep_alive.rs) plays only then. -->
    <key>UIBackgroundModes</key>
    <array>
        <string>audio</string>
    </array>
    <!-- A password manager's export arrives as this activity (Credential
         Exchange), as on the Mac. -->
    <key>NSUserActivityTypes</key>
    <array>
        <string>ASCredentialExchangeActivity</string>
        <string>ASCredentialExchangeActivityType</string>
        <!-- A terminal on a Mac, continued on another device (Handoff,
             desktop/core/src/handoff.rs ACTIVITY). -->
        <string>Roy-Kid.Tether.terminal</string>
    </array>
    <!-- A plugin at work shows on the lock screen and in the island
         (scripts/live-activity.sh); a tap comes back as tether://plugin/<id>.
         ssh:// links open the host they name, or a new one filled in. -->
    <key>NSSupportsLiveActivities</key><true/>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>$TETHER_BUNDLE_ID</string>
            <key>CFBundleURLSchemes</key><array><string>tether</string><string>ssh</string></array>
        </dict>
    </array>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Tether connects to SSH servers on this network, and to your Mac to continue the terminal in front there.</string>
    <key>UIApplicationSceneManifest</key>
    <dict>
        <key>UIApplicationSupportsMultipleScenes</key><false/>
        <key>UISceneConfigurations</key>
        <dict>
            <key>UIWindowSceneSessionRoleApplication</key>
            <array>
                <dict>
                    <key>UISceneConfigurationName</key><string>Default Configuration</string>
                    <key>UISceneDelegateClassName</key><string>GPUIIosSceneDelegate</string>
                </dict>
            </array>
        </dict>
    </dict>
    <key>UISupportedInterfaceOrientations</key>
    <array>
        <string>UIInterfaceOrientationPortrait</string>
        <string>UIInterfaceOrientationLandscapeLeft</string>
        <string>UIInterfaceOrientationLandscapeRight</string>
    </array>
</dict>
</plist>
PLIST
# The icon's names, as actool wrote them.
/usr/libexec/PlistBuddy -c "Merge $partial" "$APP/Info.plist"

embed_live_activity "$platform" "$APP" "$TEAM"
embed_app_intents "$platform" "$APP" "$TEAM"
embed_services_intents iOS "$platform" "$swift_triple" "$APP"
embed_file_provider "$platform" "$APP" "$TEAM" \
  || echo "No File Provider profile for ${TEAM:-this build}. Hosts in Files require that profile." >&2

if [[ -n "$DEVICE" ]]; then
  # The container iCloud sync opens (HostCloudSync reads it on iOS); only a
  # build signed for it has one.
  /usr/libexec/PlistBuddy -c "Add :TetherCloudContainer string $TETHER_CLOUD_CONTAINER" "$APP/Info.plist"
  identity=$(signing_identity "$profile")
  cp "$profile" "$APP/embedded.mobileprovision"
  codesign --force --sign "$identity" "$APP/Frameworks/libTetherDesktopServices.dylib"
  codesign --force --sign "$identity" --entitlements "$entitlements" "$APP"
else
  codesign --force --sign - "$APP/Frameworks/libTetherDesktopServices.dylib"
  codesign --force --sign - "$APP"
fi

plutil -lint "$APP/Info.plist"
test -s "$APP/Assets.car"
codesign --verify --deep --strict "$APP"

destination="$output_dir/Tether-iOS.app"
rm -rf "$destination"
mv "$APP" "$destination"
echo "wrote $destination"
