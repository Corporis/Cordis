#!/usr/bin/env bash
# Assemble the GPUI workspace as an iPhone app: the same `cordis-desktop`
# binary the Mac runs, in a flat iOS bundle with its icon and Info.plist.
# The phone layout is the app's own (`cordis_ui::phone`); nothing here draws.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh
source scripts/bundle.sh
source scripts/credential-provider.sh
source scripts/live-activity.sh
source scripts/app-intents.sh
source scripts/services-intents.sh
source scripts/file-provider.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/build-ios-app.sh [--config debug|release] [--device --team <TEAMID>] [--output-dir <dir>]

Assemble the GPUI iPhone app into build/Cordis-iOS.app.

Options:
  --output-dir <dir>       directory for the assembled bundle (default: build)
  --config debug|release   cargo profile (default: debug)
  --device                 build for an iPhone rather than the simulator;
                           needs --team (or CORDIS_TEAM) and its iOS profile
  --team <TEAMID>          the team whose development profile signs a device build
  -h, --help               show this help

A simulator build is signed ad hoc, with the keychain's entitlements linked
into the binary, which is how the simulator reads them.
USAGE
}

CONFIG=debug
output_dir=build
TEAM="${CORDIS_TEAM:-}"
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
[[ -z "$DEVICE" || -n "$TEAM" ]] || { echo "--device needs --team (or CORDIS_TEAM)" >&2; exit 2; }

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
stage=$(mktemp -d "$output_dir/.cordis-ios.XXXXXX")
trap 'rm -rf "$stage"' EXIT
APP="$stage/Cordis.app"
mkdir -p "$APP"

# What the keychain checks: the app's identifier and its one access group.
entitlements="$stage/entitlements.plist"
# The Xcode target embeds the extensions and signs the app itself.
if [[ -n "$DEVICE" && -z "${CORDIS_XCODE_HOST_ONLY:-}" ]]; then
  # The credential provider that offers Cordis to a password manager's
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
    <key>application-identifier</key><string>$prefix.$CORDIS_BUNDLE_ID</string>
    <key>com.apple.security.application-groups</key><array><string>$CORDIS_IOS_FILES_GROUP</string></array>
</dict>
</plist>
PLIST
fi
/usr/libexec/PlistBuddy -c 'Add :keychain-access-groups array' \
  -c "Add :keychain-access-groups:0 string $prefix.$CORDIS_BUNDLE_ID" "$entitlements"

flags=(--locked -p cordis-desktop --bin cordis-desktop --target "$target")
[[ "$CONFIG" == release ]] && flags+=(--release)
link=()
# The simulator has no signature to read entitlements from: they are a
# section of the binary, and signing them in instead stops it launching.
[[ -n "$DEVICE" ]] || link=(-- -C "link-arg=-Wl,-sectcreate,__TEXT,__entitlements,$entitlements")
IPHONEOS_DEPLOYMENT_TARGET="$MINIMUM" cargo rustc "${flags[@]}" ${link[@]+"${link[@]}"}
cp "${CARGO_TARGET_DIR:-target}/$target/$CONFIG/cordis-desktop" "$APP/cordis-desktop"
# The licence of the font the renderer compiles in (Symbols Nerd Font Mono:
# MIT, and its icon sets' CC BY 4.0 and OFL), which travel with the binary.
cp crates/cordis-render/fonts/SymbolsNerdFontMono-LICENSE.md "$APP/"

# The Apple services (`apple/`): the same Swift library the Mac loads, built
# for this platform, in the flat bundle's Frameworks.
swift_args=(--package-path apple --scratch-path "build/desktop-services-$platform" -c "$CONFIG"
  --triple "$swift_triple" --sdk "$(xcrun --sdk "$platform" --show-sdk-path)")
if [[ "$CONFIG" == release ]]; then
  swift_args+=(-debug-info-format none -Xlinker -dead_strip
    -Xlinker -exported_symbol -Xlinker _cordis_desktop_services_v1)
fi
swift build "${swift_args[@]}" --product CordisDesktopServices
services="$(swift build "${swift_args[@]}" --show-bin-path)/libCordisDesktopServices.dylib"
# An iPhone app may carry a dynamic library only as a framework: the App
# Store refuses a bare dylib in Frameworks.
framework="$APP/Frameworks/CordisDesktopServices.framework"
mkdir -p "$framework"
cp "$services" "$framework/CordisDesktopServices"
install_name_tool -id @rpath/CordisDesktopServices.framework/CordisDesktopServices \
  "$framework/CordisDesktopServices"
[[ "$CONFIG" != release ]] || xcrun strip -S -x "$framework/CordisDesktopServices"
cat > "$framework/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>CordisDesktopServices</string>
    <key>CFBundleIdentifier</key><string>$CORDIS_BUNDLE_ID.DesktopServices</string>
    <key>CFBundleExecutable</key><string>CordisDesktopServices</string>
    <key>CFBundlePackageType</key><string>FMWK</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>MinimumOSVersion</key><string>$MINIMUM</string>
$(bundle_version_keys)
$(toolchain_keys "$platform")
</dict>
</plist>
PLIST
write_privacy_manifest "$framework"
xcrun nm -gU "$framework/CordisDesktopServices" | grep -q " _cordis_desktop_services_v1$" \
  || { echo "The Apple services library is missing its v1 entry point." >&2; exit 1; }

partial="$stage/asset-info.plist"
xcrun actool "$PWD/apple/Assets.xcassets" "$PWD/apple/AppIcon.icon" \
  --compile "$APP" \
  --platform "$platform" \
  --minimum-deployment-target "$MINIMUM" \
  --app-icon AppIcon \
  --target-device iphone \
  --output-partial-info-plist "$partial" \
  --notices --warnings

# A flat bundle: iOS keeps the executable at the top. Only what this app
# does is declared — GPUI's scene delegate, its orientations, its icon, the
# background work the person starts.
cat > "$APP/Info.plist" <<PLIST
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
$(toolchain_keys "$platform")
$(export_compliance_keys)
    <key>CFBundleDevelopmentRegion</key><string>en</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>LSRequiresIPhoneOS</key><true/>
    <key>MinimumOSVersion</key><string>$MINIMUM</string>
    <key>UIDeviceFamily</key><array><integer>1</integer></array>
    <key>UILaunchScreen</key><dict/>
    <!-- Transfers and Keep in Background run as continued-processing
         tasks the person starts (workspace/background.rs, ContinuedWork.swift);
         each submission is <bundle>.<kind>.<UUID>. -->
    <key>BGTaskSchedulerPermittedIdentifiers</key>
    <array>
        <string>$CORDIS_BUNDLE_ID.transfer.*</string>
        <string>$CORDIS_BUNDLE_ID.keep.*</string>
    </array>
    <!-- A password manager's export arrives as this activity (Credential
         Exchange), as on the Mac. -->
    <key>NSUserActivityTypes</key>
    <array>
        <string>ASCredentialExchangeActivity</string>
        <string>ASCredentialExchangeActivityType</string>
        <!-- A terminal on a Mac, continued on another device (Handoff,
             desktop/core/src/handoff.rs ACTIVITY). -->
        <string>Roy-Kid.Cordis.terminal</string>
    </array>
    <!-- A plugin at work shows on the lock screen and in the island
         (scripts/live-activity.sh); a tap comes back as cordis://plugin/<id>.
         ssh:// links open the host they name, or a new one filled in. -->
    <key>NSSupportsLiveActivities</key><true/>
    <key>CFBundleURLTypes</key>
    <array>
        <dict>
            <key>CFBundleURLName</key><string>$CORDIS_BUNDLE_ID</string>
            <key>CFBundleURLSchemes</key><array><string>cordis</string><string>ssh</string></array>
        </dict>
    </array>
    <!-- This device's own key signs only after Face ID (Decisions/0035). -->
    <key>NSFaceIDUsageDescription</key>
    <string>Confirm it's you before this iPhone's key signs you in.</string>
    <key>NSLocalNetworkUsageDescription</key>
    <string>Cordis connects to SSH servers on this network, and to your Mac to continue the terminal in front there.</string>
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
/usr/libexec/PlistBuddy -c "Merge \"$partial\"" "$APP/Info.plist"
write_privacy_manifest "$APP"

embed_services_intents iOS "$platform" "$swift_triple" "$APP"
if [[ -z "${CORDIS_XCODE_HOST_ONLY:-}" ]]; then
  embed_live_activity "$platform" "$APP" "$TEAM"
  embed_app_intents "$platform" "$APP" "$TEAM"
  embed_file_provider "$platform" "$APP" "$TEAM" \
    || echo "No File Provider profile for ${TEAM:-this build}. Hosts in Files require that profile." >&2
fi

if [[ -n "$DEVICE" ]]; then
  # The container iCloud sync opens (HostCloudSync reads it on iOS); only a
  # build signed for it has one.
  /usr/libexec/PlistBuddy -c "Add :CordisCloudContainer string $CORDIS_CLOUD_CONTAINER" "$APP/Info.plist"
fi
if [[ -n "$DEVICE" && -z "${CORDIS_XCODE_HOST_ONLY:-}" ]]; then
  identity=$(signing_identity "$profile")
  cp "$profile" "$APP/embedded.mobileprovision"
  codesign --force --sign "$identity" "$framework"
  codesign --force --sign "$identity" --entitlements "$entitlements" "$APP"
else
  codesign --force --sign - "$framework"
  codesign --force --sign - "$APP"
fi

plutil -lint "$APP/Info.plist"
test -s "$APP/Assets.car"
test -s "$APP/SymbolsNerdFontMono-LICENSE.md"
codesign --verify --deep --strict "$APP"

destination="$output_dir/Cordis-iOS.app"
rm -rf "$destination"
mv "$APP" "$destination"
echo "wrote $destination"
