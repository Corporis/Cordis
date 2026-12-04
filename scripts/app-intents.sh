# The App Intents extension, sourced by build-ios-app.sh after signing.sh.
#
# Shortcuts' Connect to Host (apple/Extensions/Intents). The extension
# knows no host: it opens `ssh://<name>`, which the app resolves against
# its library. Xcode is not what builds it, so this does what Xcode would:
# the compiler gathers the intents' constant values, and the metadata
# processor turns them into the Metadata.appintents the system reads. A
# simulator signs it ad hoc. A device needs a development profile for the
# extension's bundle id, its own or the team's wildcard; without one the
# app still installs, and ssh:// links still open hosts from Open URL.

# embed_app_intents <iphoneos|iphonesimulator> <app> [team]
embed_app_intents() {
  local sdk="$1" app="$2" team="${3:-}" target appex binary work sdk_root toolchain xcode
  case "$sdk" in
    iphoneos) target=arm64-apple-ios26.0 ;;
    iphonesimulator) target=arm64-apple-ios26.0-simulator ;;
    *) echo "unknown sdk: $sdk" >&2; return 2 ;;
  esac
  appex="$app/Extensions/TetherIntents.appex"
  binary="$appex/TetherIntents"
  work=$(mktemp -d)
  rm -rf "$appex"
  mkdir -p "$appex" || return 1
  # What the compiler is asked to keep the constant values of: the kinds
  # the metadata processor reads.
  printf '%s' '["AppIntent","AppEntity","AppEnum","AppIntentsExtension","AppIntentsPackage","AppShortcutsProvider","DynamicOptionsProvider","EntityQuery","TransientEntity"]' \
    > "$work/protocols.json"
  xcrun --sdk "$sdk" swiftc -parse-as-library -application-extension -O -wmo \
    -module-name TetherIntents -target "$target" \
    -emit-const-values-path "$work/TetherIntents.swiftconstvalues" \
    -Xfrontend -const-gather-protocols-file -Xfrontend "$work/protocols.json" \
    apple/Extensions/Intents/*.swift \
    -o "$binary" >&2 || { rm -rf "$appex" "$work"; return 1; }

  ls "$PWD"/apple/Extensions/Intents/*.swift > "$work/sources.txt"
  echo "$work/TetherIntents.swiftconstvalues" > "$work/constants.txt"
  sdk_root=$(xcrun --sdk "$sdk" --show-sdk-path)
  toolchain=$(dirname "$(dirname "$(dirname "$(xcrun --find swiftc)")")")
  xcode=$(xcodebuild -version | awk '/Build version/ { print $3 }')
  xcrun appintentsmetadataprocessor --force --no-app-shortcuts-localization \
    --output "$appex" --toolchain-dir "$toolchain" --module-name TetherIntents \
    --sdk-root "$sdk_root" --xcode-version "$xcode" --platform-family iOS \
    --deployment-target 26.0 --target-triple "$target" \
    --source-file-list "$work/sources.txt" --swift-const-vals-list "$work/constants.txt" \
    >/dev/null 2>&1 || { echo "App Intents metadata failed." >&2; rm -rf "$appex" "$work"; return 1; }
  rm -rf "$work"
  [[ -f "$appex/Metadata.appintents/extract.actionsdata" ]] \
    || { echo "App Intents metadata is missing." >&2; rm -rf "$appex"; return 1; }

  cat > "$appex/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>TetherIntents</string>
    <key>CFBundleDisplayName</key><string>Tether</string>
    <key>CFBundleIdentifier</key><string>$TETHER_INTENTS_ID</string>
    <key>CFBundleExecutable</key><string>TetherIntents</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
    <key>CFBundleShortVersionString</key><string>0.1.0</string>
    <key>CFBundleVersion</key><string>1</string>
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>MinimumOSVersion</key><string>26.0</string>
    <key>EXAppExtensionAttributes</key>
    <dict>
        <key>EXExtensionPointIdentifier</key><string>com.apple.appintents-extension</string>
    </dict>
</dict>
</plist>
PLIST

  if [[ "$sdk" == iphoneos ]]; then
    local profile identity entitlements
    profile=$(signing_profile ios "$team" "$TETHER_INTENTS_ID" none 2>/dev/null) || {
      echo "No App Intents profile for $team; Shortcuts opens hosts by URL." >&2
      rm -rf "$appex"
      return 0
    }
    identity=$(signing_identity "$profile") || { rm -rf "$appex"; return 1; }
    entitlements=$(mktemp)
    cat > "$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>application-identifier</key><string>$team.$TETHER_INTENTS_ID</string>
    <key>com.apple.developer.team-identifier</key><string>$team</string>
    <key>get-task-allow</key><true/>
</dict>
</plist>
PLIST
    cp "$profile" "$appex/embedded.mobileprovision"
    codesign --force --sign "$identity" --entitlements "$entitlements" "$appex" >&2 \
      || { rm -rf "$appex" "$entitlements"; return 1; }
    rm -f "$entitlements"
  else
    codesign --force --sign - "$appex" >/dev/null 2>&1 || { rm -rf "$appex"; return 1; }
  fi
}
