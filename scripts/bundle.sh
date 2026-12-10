# What every bundle the scripts assemble says about itself, sourced by
# build-app.sh and build-ios-app.sh (and, through them, by every extension
# script).
#
# Xcode writes these for a bundle it builds; these bundles are assembled by
# scripts, so this writes what Xcode would. App Store Connect reads them:
# the version an upload claims, the toolchain it was built with (DT*), the
# export questions it has already answered (ITS*), and the privacy manifest
# of every bundle that runs code.

# The version people see is the workspace's (Cargo.toml). The build number
# only has to rise with every upload of that version; the commit count does,
# and CORDIS_BUILD overrides it for a second upload of the same commit.
CORDIS_VERSION="${CORDIS_VERSION:-$(awk -F'"' '/^\[workspace.package\]/{p=1} p && /^version *=/{print $2; exit}' Cargo.toml)}"
CORDIS_BUILD="${CORDIS_BUILD:-$(git rev-list --count HEAD 2>/dev/null || echo 1)}"

# bundle_version_keys
#
# The two version keys, the same in an app and in each of its extensions:
# App Store Connect refuses an extension whose version is not its app's.
bundle_version_keys() {
  cat <<PLIST
    <key>CFBundleShortVersionString</key><string>$CORDIS_VERSION</string>
    <key>CFBundleVersion</key><string>$CORDIS_BUILD</string>
PLIST
}

# toolchain_keys <macosx|iphoneos|iphonesimulator>
#
# The DT* keys Xcode stamps into a bundle it builds, read from the selected
# Xcode (`.xcode-version` pins which). App Store Connect checks them to know
# which SDK a binary was built against.
toolchain_keys() {
  local sdk="$1" platform supported xcode_version xcode_build xcode
  case "$sdk" in
    macosx) platform=macosx; supported=MacOSX ;;
    iphoneos) platform=iphoneos; supported=iPhoneOS ;;
    iphonesimulator) platform=iphonesimulator; supported=iPhoneSimulator ;;
    *) echo "unknown sdk: $sdk" >&2; return 2 ;;
  esac
  xcode_version=$(xcodebuild -version | awk '/^Xcode/ { print $2 }')
  xcode_build=$(xcodebuild -version | awk '/Build version/ { print $3 }')
  # "27.2" → "2720", "27.2.1" → "2721": Xcode's own spelling of itself.
  xcode=$(awk -F. '{ printf "%d%d%d", $1, $2, $3 }' <<<"$xcode_version")
  # Every device binary we ship is arm64-only, including embedded extensions.
  if [[ "$sdk" == iphoneos ]]; then
    echo '    <key>UIRequiredDeviceCapabilities</key><array><string>arm64</string></array>'
  fi
  cat <<PLIST
    <key>CFBundleSupportedPlatforms</key><array><string>$supported</string></array>
    <key>DTCompiler</key><string>com.apple.compilers.llvm.clang.1_0</string>
    <key>DTPlatformName</key><string>$platform</string>
    <key>DTPlatformVersion</key><string>$(xcrun --sdk "$sdk" --show-sdk-platform-version)</string>
    <key>DTPlatformBuild</key><string>$(xcrun --sdk "$sdk" --show-sdk-build-version)</string>
    <key>DTSDKName</key><string>$sdk$(xcrun --sdk "$sdk" --show-sdk-version)</string>
    <key>DTSDKBuild</key><string>$(xcrun --sdk "$sdk" --show-sdk-build-version)</string>
    <key>DTXcode</key><string>$xcode</string>
    <key>DTXcodeBuild</key><string>$xcode_build</string>
    <key>BuildMachineOSBuild</key><string>$(sw_vers -buildVersion)</string>
PLIST
}

# export_compliance_keys
#
# Without an Apple-issued code the publisher answers the encryption
# questionnaire in App Store Connect for this build.
export_compliance_keys() {
  [[ -n "${CORDIS_EXPORT_COMPLIANCE_CODE:-}" ]] || return 0
  cat <<PLIST
    <key>ITSAppUsesNonExemptEncryption</key><true/>
    <key>ITSEncryptionExportComplianceCode</key><string>$CORDIS_EXPORT_COMPLIANCE_CODE</string>
PLIST
}

# write_privacy_manifest <directory>
#
# PrivacyInfo.xcprivacy for a bundle that runs our code. Nothing is
# collected and nothing tracks: the host library goes to the person's own
# iCloud database, which is theirs, not ours. What the code does use is the
# APIs Apple asks a reason for:
#   - file timestamps: an edit copy is compared with the far side by size
#     and time, the cache is swept by age (C617.1, inside the app's
#     container; 3B52.1, files the person opened or granted);
#   - system boot time: every elapsed-time measurement (Rust's Instant is
#     mach_absolute_time) (35F9.1);
#   - user defaults: the app's own (CA92.1).
write_privacy_manifest() {
  local directory="$1"
  mkdir -p "$directory"
  cat > "$directory/PrivacyInfo.xcprivacy" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>NSPrivacyTracking</key><false/>
    <key>NSPrivacyTrackingDomains</key><array/>
    <key>NSPrivacyCollectedDataTypes</key><array/>
    <key>NSPrivacyAccessedAPITypes</key>
    <array>
        <dict>
            <key>NSPrivacyAccessedAPIType</key><string>NSPrivacyAccessedAPICategoryFileTimestamp</string>
            <key>NSPrivacyAccessedAPITypeReasons</key><array><string>C617.1</string><string>3B52.1</string></array>
        </dict>
        <dict>
            <key>NSPrivacyAccessedAPIType</key><string>NSPrivacyAccessedAPICategorySystemBootTime</string>
            <key>NSPrivacyAccessedAPITypeReasons</key><array><string>35F9.1</string></array>
        </dict>
        <dict>
            <key>NSPrivacyAccessedAPIType</key><string>NSPrivacyAccessedAPICategoryUserDefaults</string>
            <key>NSPrivacyAccessedAPITypeReasons</key><array><string>CA92.1</string></array>
        </dict>
    </array>
</dict>
</plist>
PLIST
  plutil -lint "$directory/PrivacyInfo.xcprivacy" >/dev/null
}
