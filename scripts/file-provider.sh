# The Files extension, sourced by build-app.sh and build-ios-app.sh after
# signing.sh.
#
# A host's files in Finder and in the Files app (Decisions/0037):
# apple/Extensions/FileProvider, with everything it does to a host in
# desktop/file-provider, a static library behind one C entry point. It
# logs in with what the desktop keeps for it in the app's keychain group,
# so it is signed into that group. A Mac runs an extension only in a
# sandbox, which lets it out to the network and nowhere else. An ad-hoc
# Mac build carries none: a keychain group is a team's. The simulator
# reads entitlements from a section of the binary, as it does the app's.

# embed_file_provider <macos|iphoneos|iphonesimulator> <app> [team]
#
# Builds the extension into the app bundle and signs it. Fails, embedding
# nothing, when a Mac or a device build's team has no profile for it;
# ./scripts/provision.sh asks for one. Called as an `if` condition, where
# `set -e` does not reach, so every step that can fail says so itself.
embed_file_provider() {
  local sdk="$1" app="$2" team="${3:-}" profile="" appex contents binary rust target prefix
  local application=application-identifier debug=get-task-allow sandbox="" minimum section=()
  local document_group="$CORDIS_IOS_FILES_GROUP"
  case "$sdk" in
    macos)
      # Rust calls this Mac's arm64 aarch64.
      rust="$(uname -m | sed 's/^arm64$/aarch64/')-apple-darwin"
      target="$(uname -m)-apple-macos26.0"; sdk=macosx
      appex="$app/Contents/PlugIns/CordisFiles.appex"; contents="$appex/Contents"
      binary="$contents/MacOS/CordisFiles"; prefix="$team"
      document_group="$team.$CORDIS_BUNDLE_ID"
      application=com.apple.application-identifier; debug=com.apple.security.get-task-allow
      sandbox="<key>com.apple.security.app-sandbox</key><true/><key>com.apple.security.network.client</key><true/>"
      minimum="<key>LSMinimumSystemVersion</key><string>26.0</string>"
      ;;
    iphoneos|iphonesimulator)
      rust=aarch64-apple-ios; target=arm64-apple-ios26.0; prefix="$team"
      if [[ "$sdk" == iphonesimulator ]]; then
        rust=aarch64-apple-ios-sim; target=arm64-apple-ios26.0-simulator; prefix=SIMULATOR
      fi
      appex="$app/PlugIns/CordisFiles.appex"; contents="$appex"; binary="$contents/CordisFiles"
      minimum="<key>MinimumOSVersion</key><string>26.0</string>"
      ;;
    *) echo "unknown sdk: $sdk" >&2; return 2 ;;
  esac
  if [[ "$sdk" != iphonesimulator ]]; then
    [[ -n "$team" ]] || return 1
    local platform=ios
    [[ "$sdk" == macosx ]] && platform=macos
    profile=$(signing_profile "$platform" "$team" "$CORDIS_FILES_ID" none 2>/dev/null) || return 1
  fi

  local entitlements
  entitlements=$(mktemp)
  cat > "$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>$application</key><string>$prefix.$CORDIS_FILES_ID</string>
    <key>keychain-access-groups</key><array><string>$prefix.$CORDIS_BUNDLE_ID</string></array>
    <key>com.apple.security.application-groups</key><array><string>$document_group</string></array>
    $sandbox
    <key>$debug</key><true/>
</dict>
</plist>
PLIST
  [[ -n "$profile" ]] || section=(-Xlinker -sectcreate -Xlinker __TEXT -Xlinker __entitlements -Xlinker "$entitlements")
  if [[ -n "$profile" ]]; then
    /usr/libexec/PlistBuddy -c "Add :com.apple.developer.team-identifier string $team" "$entitlements"
  fi

  # Always optimised: the library is the whole SSH stack, and an unoptimised
  # one is several times the size an extension should be.
  MACOSX_DEPLOYMENT_TARGET=26.0 IPHONEOS_DEPLOYMENT_TARGET=26.0 \
    cargo build --locked --release -p cordis-file-provider --target "$rust" >&2 \
    || { rm -f "$entitlements"; return 1; }
  rm -rf "$appex"
  mkdir -p "$(dirname "$binary")" || return 1
  xcrun --sdk "$sdk" swiftc -parse-as-library -application-extension -O \
    -module-name CordisFiles -target "$target" apple/Extensions/FileProvider/*.swift \
    -L "${CARGO_TARGET_DIR:-target}/$rust/release" -lcordis_file_provider \
    -framework Security -framework SystemConfiguration ${section[@]+"${section[@]}"} \
    -Xlinker -e -Xlinker _NSExtensionMain -o "$binary" >&2 \
    || { rm -rf "$appex" "$entitlements"; return 1; }
  xcrun strip -S -x "$binary" || { rm -rf "$appex" "$entitlements"; return 1; }

  cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>CordisFiles</string>
    <key>CFBundleDisplayName</key><string>Cordis</string>
    <key>CFBundleIdentifier</key><string>$CORDIS_FILES_ID</string>
    <key>CFBundleExecutable</key><string>CordisFiles</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
$(bundle_version_keys)
$(toolchain_keys "$sdk")
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    $minimum
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>com.apple.fileprovider-nonui</string>
        <key>NSExtensionFileProviderDocumentGroup</key><string>$document_group</string>
        <key>NSExtensionPrincipalClass</key><string>CordisFiles.FileProviderExtension</string>
        <key>NSExtensionFileProviderSupportsEnumeration</key><true/>
    </dict>
</dict>
</plist>
PLIST
  local resources="$contents"
  [[ "$sdk" != macosx ]] || resources="$contents/Resources"
  write_privacy_manifest "$resources" || { rm -rf "$appex" "$entitlements"; return 1; }

  if [[ -n "$profile" ]]; then
    local identity embedded="$contents/embedded.provisionprofile"
    [[ "$sdk" == macosx ]] || embedded="$contents/embedded.mobileprovision"
    identity=$(signing_identity "$profile") || { rm -rf "$appex" "$entitlements"; return 1; }
    cp "$profile" "$embedded" || { rm -rf "$appex" "$entitlements"; return 1; }
    codesign --force ${CORDIS_HARDENED:+--options runtime} --sign "$identity" --entitlements "$entitlements" "$appex" >&2 \
      || { rm -rf "$appex" "$entitlements"; return 1; }
  else
    codesign --force --sign - "$appex" >&2 || { rm -rf "$appex" "$entitlements"; return 1; }
  fi
  rm -f "$entitlements"
}
