#!/usr/bin/env bash
# Creates or renews the development profiles the signed builds use, and
# registers every identifier the App Store builds need.
#
# The app is assembled by scripts rather than by an Xcode project, and only
# Xcode's automatic signing knows how to ask Apple for a profile with the
# account a person is already signed into. So this writes a throwaway project
# that declares the same identifiers and capabilities, and lets Xcode register
# them — on the Mac and the iPhone, the bundle ID, the iCloud container and
# its push notifications, the credential provider extension and its AutoFill
# capability, the Files extension; on the iPhone the Live Activity and App
# Intents extensions too; this Mac — and download the profiles into its own
# store, where signing.sh finds them. Nothing of the project is kept. The
# App Store profiles are made the same way when scripts/archive.sh exports.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh

usage() {
  cat <<'EOF'
Usage: ./scripts/provision.sh --team <TEAMID>

Ask Xcode to create or renew the Mac and iPhone development profiles for Cordis.

Options:
  --team <TEAMID>   the Apple developer team to sign with (or CORDIS_TEAM)
  -h, --help        show this help

Needs Xcode signed into the team's account and xcodegen (brew install xcodegen).
EOF
}

TEAM="${CORDIS_TEAM:-}"
while [[ $# -gt 0 ]]; do
  case "$1" in
    --team) TEAM="${2:?--team needs a value}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ -n "$TEAM" ]] || { echo "--team is required" >&2; usage >&2; exit 2; }
command -v xcodegen >/dev/null || { echo "xcodegen not found: brew install xcodegen" >&2; exit 1; }

work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$work/src" "$work/provider" "$work/files" "$work/live" "$work/intents"
echo 'print("provision")' >"$work/src/main.swift"
echo 'import Foundation' >"$work/live/Live.swift"
echo 'import Foundation' >"$work/intents/Intents.swift"
# Only its identifier is registered: the extension itself is built by
# file-provider.sh.
echo 'import Foundation' >"$work/files/Files.swift"
cat >"$work/files/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>$(PRODUCT_BUNDLE_IDENTIFIER)</string>
    <key>CFBundleExecutable</key><string>$(EXECUTABLE_NAME)</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
    <key>CFBundleShortVersionString</key><string>0.0.0</string>
    <key>CFBundleVersion</key><string>0</string>
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>com.apple.fileprovider-nonui</string>
        <key>NSExtensionPrincipalClass</key><string>NSObject</string>
    </dict>
</dict>
</plist>
EOF
# The Live Activity and App Intents extensions are only registered here too.
cp "$work/files/Info.plist" "$work/live/Info.plist"
cp "$work/files/Info.plist" "$work/intents/Info.plist"
cp apple/Extensions/CredentialProvider/*.swift "$work/provider/"
cat >"$work/provider/Info.plist" <<'EOF'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleIdentifier</key><string>$(PRODUCT_BUNDLE_IDENTIFIER)</string>
    <key>CFBundleExecutable</key><string>$(EXECUTABLE_NAME)</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
    <key>CFBundleShortVersionString</key><string>0.0.0</string>
    <key>CFBundleVersion</key><string>0</string>
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>com.apple.authentication-services-credential-provider-ui</string>
        <key>NSExtensionPrincipalClass</key><string>$(PRODUCT_MODULE_NAME).CredentialProviderViewController</string>
    </dict>
</dict>
</plist>
EOF

# target <Mac|iOS> <macOS|iOS> [extra dependency target…]
target() {
  local suffix="$1" platform="$2" sandbox="" push="aps-environment" extra
  local files_group="com.apple.security.application-groups: [$CORDIS_IOS_FILES_GROUP]"
  shift 2
  # A Mac runs its app and its extensions only in a sandbox. CloudKit's
  # change notifications are push, which the app's profile has to grant.
  if [[ "$platform" == macOS ]]; then
    sandbox="com.apple.security.app-sandbox: true"
    push="com.apple.developer.aps-environment"
    files_group=""
  fi
  cat <<EOF
  Cordis$suffix:
    type: application
    platform: $platform
    deploymentTarget: "26.0"
    sources: [src]
    dependencies:
      - target: Provider$suffix
      - target: Files$suffix
EOF
  for extra in "$@"; do
    echo "      - target: $extra"
  done
  cat <<EOF
    entitlements:
      path: $suffix.entitlements
      properties:
        com.apple.developer.icloud-container-identifiers: [$CORDIS_CLOUD_CONTAINER]
        com.apple.developer.icloud-services: [CloudKit]
        $push: development
        $AUTOFILL_ENTITLEMENT: true
        $files_group
        $sandbox
  Provider$suffix:
    type: app-extension
    platform: $platform
    deploymentTarget: "26.0"
    sources: [provider]
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: $CORDIS_PROVIDER_ID
        INFOPLIST_FILE: provider/Info.plist
        GENERATE_INFOPLIST_FILE: NO
    entitlements:
      path: Provider$suffix.entitlements
      properties:
        $AUTOFILL_ENTITLEMENT: true
        $sandbox
  Files$suffix:
    type: app-extension
    platform: $platform
    deploymentTarget: "26.0"
    sources: [files]
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: $CORDIS_FILES_ID
        INFOPLIST_FILE: files/Info.plist
        GENERATE_INFOPLIST_FILE: NO
    entitlements:
      path: Files$suffix.entitlements
      properties:
        $sandbox
        com.apple.security.network.client: true
        $files_group
        keychain-access-groups: [$TEAM.$CORDIS_BUNDLE_ID]
EOF
}

# extension <target> <folder> <bundle id>: an iPhone extension, registered
# and nothing more.
extension() {
  cat <<EOF
  $1:
    type: app-extension
    platform: iOS
    deploymentTarget: "26.0"
    sources: [$2]
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: $3
        INFOPLIST_FILE: $2/Info.plist
        GENERATE_INFOPLIST_FILE: NO
EOF
}

{
  cat <<EOF
name: CordisProvision
settings:
  base:
    DEVELOPMENT_TEAM: $TEAM
    CODE_SIGN_STYLE: Automatic
    PRODUCT_BUNDLE_IDENTIFIER: $CORDIS_BUNDLE_ID
    GENERATE_INFOPLIST_FILE: YES
targets:
EOF
  target Mac macOS
  target iOS iOS LiveiOS IntentsiOS
  extension LiveiOS live "$CORDIS_LIVE_ID"
  extension IntentsiOS intents "$CORDIS_INTENTS_ID"
} >"$work/project.yml"

(cd "$work" && xcodegen generate --quiet)

# A concrete Mac rather than a generic destination: only then does Xcode
# register this machine, and a Mac development profile lists the Macs it runs on.
provision() {
  echo "== $1 =="
  xcodebuild -project "$work/CordisProvision.xcodeproj" -scheme "$1" -destination "$2" \
    -derivedDataPath "$work/DerivedData" \
    -allowProvisioningUpdates -allowProvisioningDeviceRegistration \
    build >"$work/$1.log" 2>&1 || {
    grep -E "error:" "$work/$1.log" >&2 || tail -20 "$work/$1.log" >&2
    exit 1
  }
}

provision CordisMac "platform=macOS,arch=$(uname -m)"
# Any iPhone the team has registered; none need be connected.
provision CordisiOS "generic/platform=iOS"

echo "macOS: $(signing_profile macos "$TEAM" "$CORDIS_BUNDLE_ID" icloud+autofill)"
echo "       $(signing_profile macos "$TEAM" "$CORDIS_PROVIDER_ID" autofill)"
echo "       $(signing_profile macos "$TEAM" "$CORDIS_FILES_ID" none)"
echo "iOS:   $(signing_profile ios "$TEAM" "$CORDIS_BUNDLE_ID" icloud+autofill)"
echo "       $(signing_profile ios "$TEAM" "$CORDIS_PROVIDER_ID" autofill)"
echo "       $(signing_profile ios "$TEAM" "$CORDIS_FILES_ID" none)"
echo "       $(signing_profile ios "$TEAM" "$CORDIS_LIVE_ID" none)"
echo "       $(signing_profile ios "$TEAM" "$CORDIS_INTENTS_ID" none)"
