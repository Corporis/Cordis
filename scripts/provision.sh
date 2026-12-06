#!/usr/bin/env bash
# Creates or renews the development profiles the signed builds use.
#
# The app is assembled by scripts rather than by an Xcode project, and only
# Xcode's automatic signing knows how to ask Apple for a profile with the
# account a person is already signed into. So this writes a throwaway project
# that declares the same identifiers and capabilities, and lets Xcode register
# them — the bundle ID, the iCloud container, the credential provider
# extension and its AutoFill capability, the Files extension, this Mac —
# and download the profiles into its own store, where signing.sh finds them.
# Nothing of the project is kept.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh

usage() {
  cat <<'EOF'
Usage: ./scripts/provision.sh --team <TEAMID>

Ask Xcode to create or renew the Mac development profiles for Cordis.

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
mkdir -p "$work/src" "$work/provider" "$work/files"
echo 'print("provision")' >"$work/src/main.swift"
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

target() {
  # A Mac runs an extension only in a sandbox.
  cat <<EOF
  Cordis$1:
    type: application
    platform: $2
    deploymentTarget: "26.0"
    sources: [src]
    dependencies:
      - target: Provider$1
      - target: Files$1
    entitlements:
      path: $1.entitlements
      properties:
        com.apple.developer.icloud-container-identifiers: [$CORDIS_CLOUD_CONTAINER]
        com.apple.developer.icloud-services: [CloudKit]
        $AUTOFILL_ENTITLEMENT: true
  Provider$1:
    type: app-extension
    platform: $2
    deploymentTarget: "26.0"
    sources: [provider]
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: $CORDIS_PROVIDER_ID
        INFOPLIST_FILE: provider/Info.plist
        GENERATE_INFOPLIST_FILE: NO
    entitlements:
      path: Provider$1.entitlements
      properties:
        $AUTOFILL_ENTITLEMENT: true
        com.apple.security.app-sandbox: true
  Files$1:
    type: app-extension
    platform: $2
    deploymentTarget: "26.0"
    sources: [files]
    settings:
      base:
        PRODUCT_BUNDLE_IDENTIFIER: $CORDIS_FILES_ID
        INFOPLIST_FILE: files/Info.plist
        GENERATE_INFOPLIST_FILE: NO
    entitlements:
      path: Files$1.entitlements
      properties:
        com.apple.security.app-sandbox: true
        com.apple.security.network.client: true
        keychain-access-groups: [$TEAM.$CORDIS_BUNDLE_ID]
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

echo "macOS: $(signing_profile macos "$TEAM" "$CORDIS_BUNDLE_ID" icloud+autofill)"
echo "       $(signing_profile macos "$TEAM" "$CORDIS_PROVIDER_ID" autofill)"
echo "       $(signing_profile macos "$TEAM" "$CORDIS_FILES_ID" none)"
