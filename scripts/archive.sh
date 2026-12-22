#!/usr/bin/env bash
# App Store builds. The build scripts assemble the app; this archives it as
# Xcode would, and hands the archive to Xcode's export, which re-signs it
# for distribution — making the team's distribution certificate and App
# Store profiles on first use, through the account Xcode is signed into —
# and uploads it to App Store Connect when asked. docs/app-store.md has
# what is left to do by hand.
set -euo pipefail
cd "$(dirname "$0")/.."
source scripts/signing.sh
source scripts/bundle.sh

usage() {
  cat <<'USAGE'
Usage: ./scripts/archive.sh --platform macos|ios [--team <TEAMID>] [--upload] [--output-dir <dir>]

Build Cordis for release, archive it, and export it for the App Store:
build/archive/export-macos/Cordis.pkg or build/archive/export-ios/Cordis.ipa.

Options:
  --platform macos|ios   which app
  --team <TEAMID>        the team to sign with (or CORDIS_TEAM)
  --upload               upload to App Store Connect instead of exporting a file;
                         the app record must already exist there
  --output-dir <dir>     where the archive and the export go (default: build/archive)
  -h, --help             show this help

The build number is CORDIS_BUILD, or the commit count; each upload of a
version needs a higher one.
USAGE
}

PLATFORM=
TEAM="${CORDIS_TEAM:-}"
DESTINATION=export
output_dir=build/archive
while [[ $# -gt 0 ]]; do
  case "$1" in
    --platform) PLATFORM="${2:?--platform needs macos or ios}"; shift 2 ;;
    --team) TEAM="${2:?--team needs a value}"; shift 2 ;;
    --upload) DESTINATION=upload; shift ;;
    --output-dir) output_dir="${2:?--output-dir needs a directory}"; shift 2 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "unknown option: $1" >&2; usage >&2; exit 2 ;;
  esac
done
[[ "$PLATFORM" == macos || "$PLATFORM" == ios ]] || { echo "--platform must be macos or ios" >&2; exit 2; }
[[ -n "$TEAM" ]] || { echo "--team (or CORDIS_TEAM) is required" >&2; exit 2; }

mkdir -p "$output_dir"
output_dir="$(cd "$output_dir" && pwd -P)"
stage=$(mktemp -d "$output_dir/.archive.XXXXXX")
trap 'rm -rf "$stage"' EXIT

# Line tables in a dSYM beside the binary, so App Store Connect can
# symbolicate a crash; the binary itself carries no debug info.
export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only
export CARGO_PROFILE_RELEASE_STRIP=none
export CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed
target="${CARGO_TARGET_DIR:-target}"

case "$PLATFORM" in
  macos)
    ./scripts/build-app.sh --sandbox --config release --team "$TEAM" --output-dir "$stage"
    app="$stage/Cordis.app"
    dsym="$target/release/cordis-desktop.dSYM"
    # Every extension, or the App Store build silently lacks a feature.
    expected=(Contents/PlugIns/CredentialProvider.appex Contents/PlugIns/CordisFiles.appex)
    ;;
  ios)
    ./scripts/build-ios-app.sh --config release --device --team "$TEAM" --output-dir "$stage"
    app="$stage/Cordis-iOS.app"
    dsym="$target/aarch64-apple-ios/release/cordis-desktop.dSYM"
    expected=(PlugIns/CredentialProvider.appex PlugIns/CordisFiles.appex
      PlugIns/CordisLiveActivity.appex Extensions/CordisIntents.appex
      Frameworks/CordisDesktopServices.framework)
    ;;
esac
for part in "${expected[@]}"; do
  [[ -d "$app/$part" ]] || {
    echo "$part is missing from the build; run ./scripts/provision.sh --team $TEAM" >&2
    exit 1
  }
done

archive="$output_dir/Cordis-$PLATFORM-$CORDIS_VERSION-$CORDIS_BUILD.xcarchive"
rm -rf "$archive"
mkdir -p "$archive/Products/Applications" "$archive/dSYMs"
cp -R "$app" "$archive/Products/Applications/Cordis.app"
if [[ -d "$dsym" ]]; then
  cp -RH "$dsym" "$archive/dSYMs/Cordis.app.dSYM"
else
  echo "No dSYM at $dsym; crashes will not be symbolicated." >&2
fi

signer=$(codesign -dvv "$app" 2>&1 | awk -F= '/^Authority=/ && !seen { print $2; seen = 1 }')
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
        <key>SigningIdentity</key><string>$signer</string>
        <key>Team</key><string>$TEAM</string>
    </dict>
    <key>ArchiveVersion</key><integer>2</integer>
    <key>CreationDate</key><date>$(date -u +%Y-%m-%dT%H:%M:%SZ)</date>
    <key>Name</key><string>Cordis</string>
    <key>SchemeName</key><string>Cordis</string>
</dict>
</plist>
PLIST

# Distribution: the production CloudKit database, the App Store profiles,
# no get-task-allow. Automatic signing makes whatever the team lacks.
options="$stage/ExportOptions.plist"
cat > "$options" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>method</key><string>app-store-connect</string>
    <key>destination</key><string>$DESTINATION</string>
    <key>teamID</key><string>$TEAM</string>
    <key>signingStyle</key><string>automatic</string>
    <key>iCloudContainerEnvironment</key><string>Production</string>
    <key>manageAppVersionAndBuildNumber</key><false/>
    <key>uploadSymbols</key><true/>
</dict>
</plist>
PLIST

export_dir="$output_dir/export-$PLATFORM"
rm -rf "$export_dir"
log="$output_dir/export-$PLATFORM.log"
xcodebuild -exportArchive -archivePath "$archive" -exportPath "$export_dir" \
  -exportOptionsPlist "$options" -allowProvisioningUpdates >"$log" 2>&1 || {
  grep -E "error:|Error " "$log" >&2 || tail -30 "$log" >&2
  echo "Export failed; the whole log is $log" >&2
  exit 1
}

if [[ "$DESTINATION" == upload ]]; then
  echo "uploaded Cordis $CORDIS_VERSION ($CORDIS_BUILD) for $PLATFORM; App Store Connect processes it next"
  exit 0
fi

# What App Store review reads first: the distribution signature and its
# entitlements.
case "$PLATFORM" in
  macos)
    package="$export_dir/Cordis.pkg"
    pkgutil --check-signature "$package" | sed -n '1,3p'
    check="$stage/check"
    pkgutil --expand-full "$package" "$check" >/dev/null
    shipped=$(find "$check" -maxdepth 4 -name Cordis.app -type d -print -quit)
    ;;
  ios)
    package="$export_dir/Cordis.ipa"
    check="$stage/check"
    mkdir -p "$check" && unzip -q "$package" -d "$check"
    shipped="$check/Payload/Cordis.app"
    ;;
esac
[[ -n "$shipped" && -d "$shipped" ]] || { echo "the export holds no Cordis.app" >&2; exit 1; }
entitlements="$stage/shipped.entitlements"
codesign -d --entitlements :- "$shipped" >"$entitlements" 2>/dev/null
# A key with dots in it, which plutil would read as a path.
entitlement() {
  python3 -c 'import plistlib, sys; print(plistlib.load(open(sys.argv[1], "rb")).get(sys.argv[2], ""))' \
    "$entitlements" "$1" | tr '[:upper:]' '[:lower:]'
}
debug=com.apple.security.get-task-allow
[[ "$PLATFORM" == macos ]] || debug=get-task-allow
[[ "$(entitlement "$debug")" != true ]] || {
  echo "the exported app still allows a debugger ($debug)" >&2
  exit 1
}
[[ "$(entitlement com.apple.developer.icloud-container-environment)" == production ]] || {
  echo "the exported app is not on the production iCloud environment" >&2
  exit 1
}
if [[ "$PLATFORM" == macos ]]; then
  [[ "$(entitlement com.apple.security.app-sandbox)" == true ]] || {
    echo "the exported Mac app is not sandboxed" >&2
    exit 1
  }
fi
echo "wrote $package"
