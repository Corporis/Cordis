#!/usr/bin/env bash
# Cordis outside the App Store: the app that is not sandboxed
# (Decisions/0041), in a disk image to drag it to Applications from.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh
source scripts/bundle.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/package-dmg.sh [--team <TEAMID>] [--notarize <profile>] [--output-dir <dir>]

Build Cordis for release and write build/dmg/Cordis-<version>.dmg.

Options:
  --team <TEAMID>        the team to sign with (or CORDIS_TEAM; default: ad hoc)
  --notarize <profile>   sign with the team's Developer ID, which Xcode makes on
                         first use, submit to Apple with this `xcrun notarytool
                         store-credentials` profile, and staple the ticket.
                         Without it the image is for this team's own Macs:
                         Gatekeeper turns it away on any other
  --output-dir <dir>     where the image goes (default: build/dmg)
  -h, --help             show this help
USAGE
}

TEAM="${CORDIS_TEAM:-}"
NOTARY=
output_dir=build/dmg
while [[ $# -gt 0 ]]; do
  case "$1" in
    --team) TEAM="${2:?--team needs a value}"; shift 2 ;;
    --notarize) NOTARY="${2:?--notarize needs a profile}"; shift 2 ;;
    --output-dir) output_dir="${2:?--output-dir needs a directory}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ -z "$NOTARY" || -n "$TEAM" ]] || { echo "--notarize needs --team" >&2; exit 2; }

mkdir -p "$output_dir"
output_dir="$(cd "$output_dir" && pwd -P)"
stage=$(mktemp -d "$output_dir/.dmg.XXXXXX")
trap 'rm -rf "$stage"' EXIT

CORDIS_TEAM="$TEAM" ./scripts/build-app.sh --config release --output-dir "$stage"
app="$stage/Cordis.app"

if [[ -n "$NOTARY" ]]; then
  # Xcode re-signs the app and its extensions with the Developer ID and the
  # profiles that go with it, as archive.sh has it do for the App Store.
  archive="$stage/Cordis.xcarchive"
  mkdir -p "$archive/Products/Applications"
  mv "$app" "$archive/Products/Applications/Cordis.app"
  cat > "$archive/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>ApplicationProperties</key>
    <dict>
        <key>ApplicationPath</key><string>Applications/Cordis.app</string>
        <key>Architectures</key><array><string>arm64</string></array>
        <key>CFBundleIdentifier</key><string>$CORDIS_BUNDLE_ID</string>
        <key>CFBundleShortVersionString</key><string>$CORDIS_VERSION</string>
        <key>CFBundleVersion</key><string>$CORDIS_BUILD</string>
        <key>Team</key><string>$TEAM</string>
    </dict>
    <key>ArchiveVersion</key><integer>2</integer>
    <key>CreationDate</key><date>$(date -u +%Y-%m-%dT%H:%M:%SZ)</date>
    <key>Name</key><string>Cordis</string>
    <key>SchemeName</key><string>Cordis</string>
</dict>
</plist>
PLIST
  cat > "$stage/ExportOptions.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key><string>developer-id</string>
    <key>teamID</key><string>$TEAM</string>
    <key>signingStyle</key><string>automatic</string>
    <key>iCloudContainerEnvironment</key><string>Production</string>
</dict>
</plist>
PLIST
  log="$output_dir/export.log"
  xcodebuild -exportArchive -archivePath "$archive" -exportPath "$stage/export" \
    -exportOptionsPlist "$stage/ExportOptions.plist" -allowProvisioningUpdates >"$log" 2>&1 || {
    grep -E "error:|Error " "$log" >&2 || tail -30 "$log" >&2
    echo "Export failed; the whole log is $log" >&2
    exit 1
  }
  app="$stage/export/Cordis.app"
fi

# What the image is for: a shell of its own, and the microphone in it.
entitlements="$stage/shipped.entitlements"
codesign -d --entitlements :- "$app" >"$entitlements" 2>/dev/null
python3 - "$entitlements" <<'PYTHON'
import plistlib
import sys

with open(sys.argv[1], "rb") as file:
    granted = plistlib.load(file)
if granted.get("com.apple.security.app-sandbox"):
    sys.exit("package-dmg: the app is sandboxed")
if not granted.get("com.apple.security.device.audio-input"):
    sys.exit("package-dmg: the app may not use the microphone")
PYTHON
codesign --verify --deep --strict "$app"

volume="$stage/volume"
mkdir "$volume"
cp -R "$app" "$volume/Cordis.app"
ln -s /Applications "$volume/Applications"
image="$stage/Cordis.dmg"
hdiutil create -quiet -volname "Cordis $CORDIS_VERSION" -srcfolder "$volume" -fs HFS+ -format UDZO "$image"
if [[ -n "$NOTARY" ]]; then
  signer=$(codesign -dvv "$app" 2>&1 | awk -F= '/^Authority=/ && !seen { print $2; seen = 1 }')
  codesign --force --timestamp --sign "$signer" "$image"
  xcrun notarytool submit "$image" --keychain-profile "$NOTARY" --wait
  xcrun stapler staple "$image"
  spctl --assess --type open --context context:primary-signature --verbose "$image"
fi
hdiutil verify -quiet "$image"
dmg="$output_dir/Cordis-$CORDIS_VERSION.dmg"
mv -f "$image" "$dmg"
echo "wrote $dmg"
