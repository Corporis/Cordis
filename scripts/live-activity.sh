# The Live Activity extension, sourced by build-ios-app.sh after signing.sh.
#
# A plugin's living status is drawn by the system, from this extension
# (apple/Extensions/LiveActivity). The app decides which plugins are at work
# (`cordis_desktop_core::live`) and the Apple services publish them. A
# simulator signs it ad hoc. A device needs a development profile for the
# extension's bundle id, its own or the team's wildcard; without one the app
# still installs and the lamp stays in the window.

# embed_live_activity <iphoneos|iphonesimulator> <app> [team]
embed_live_activity() {
  local sdk="$1" app="$2" team="${3:-}" target appex binary
  case "$sdk" in
    iphoneos) target=arm64-apple-ios26.0 ;;
    iphonesimulator) target=arm64-apple-ios26.0-simulator ;;
    *) echo "unknown sdk: $sdk" >&2; return 2 ;;
  esac
  appex="$app/PlugIns/CordisLiveActivity.appex"
  binary="$appex/CordisLiveActivity"
  rm -rf "$appex"
  mkdir -p "$appex" || return 1
  xcrun --sdk "$sdk" swiftc -parse-as-library -application-extension -O \
    -module-name CordisLiveActivity -target "$target" \
    apple/Sources/CordisDesktopServices/PluginLiveAttributes.swift \
    apple/Extensions/LiveActivity/*.swift \
    -Xlinker -e -Xlinker _NSExtensionMain -o "$binary" >&2 || { rm -rf "$appex"; return 1; }

  cat > "$appex/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>CordisLiveActivity</string>
    <key>CFBundleDisplayName</key><string>Cordis</string>
    <key>CFBundleIdentifier</key><string>$CORDIS_LIVE_ID</string>
    <key>CFBundleExecutable</key><string>CordisLiveActivity</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
$(bundle_version_keys)
$(toolchain_keys "$sdk")
    <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
    <key>MinimumOSVersion</key><string>26.0</string>
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>com.apple.widgetkit-extension</string>
    </dict>
</dict>
</plist>
PLIST
  write_privacy_manifest "$appex" || { rm -rf "$appex"; return 1; }

  if [[ "$sdk" == iphoneos ]]; then
    local profile identity entitlements
    profile=$(signing_profile ios "$team" "$CORDIS_LIVE_ID" none 2>/dev/null) || {
      echo "No Live Activity profile for $team; the lamp stays in the app." >&2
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
    <key>application-identifier</key><string>$team.$CORDIS_LIVE_ID</string>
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
