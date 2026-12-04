# The Files extension, sourced by build-app.sh after signing.sh.
#
# A host's files in Finder (Decisions/0037): apple/Extensions/FileProvider,
# with everything it does to a host in desktop/file-provider, a static
# library behind one C entry point. It logs in with what the desktop keeps
# for it in the app's keychain group, so it is signed into that group, and
# a Mac runs an extension only in a sandbox, which lets it out to the
# network and nowhere else. An ad-hoc build carries none: a keychain group
# is a team's.

# embed_file_provider <app> <team>
#
# Builds the extension into the app bundle and signs it. Fails, embedding
# nothing, when this team has no profile for it; ./scripts/provision.sh
# asks for one. Called as an `if` condition, where `set -e` does not reach,
# so every step that can fail says so itself.
embed_file_provider() {
  local app="$1" team="$2" profile appex contents binary identity entitlements target arch
  profile=$(signing_profile macos "$team" "$TETHER_FILES_ID" none 2>/dev/null) || return 1
  arch=$(uname -m)
  target="$arch-apple-macos26.0"
  appex="$app/Contents/PlugIns/TetherFiles.appex"
  contents="$appex/Contents"
  binary="$contents/MacOS/TetherFiles"

  # Always optimised: the library is the whole SSH stack, and an unoptimised
  # one is several times the size an extension should be.
  MACOSX_DEPLOYMENT_TARGET=26.0 cargo build --release -p tether-file-provider >&2 || return 1
  rm -rf "$appex"
  mkdir -p "$(dirname "$binary")" || return 1
  xcrun --sdk macosx swiftc -parse-as-library -application-extension -O \
    -module-name TetherFiles -target "$target" apple/Extensions/FileProvider/*.swift \
    -L target/release -ltether_file_provider -framework Security -framework SystemConfiguration \
    -Xlinker -e -Xlinker _NSExtensionMain -o "$binary" >&2 || { rm -rf "$appex"; return 1; }
  xcrun strip -S -x "$binary" || { rm -rf "$appex"; return 1; }

  cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>CFBundleName</key><string>TetherFiles</string>
    <key>CFBundleDisplayName</key><string>Tether</string>
    <key>CFBundleIdentifier</key><string>$TETHER_FILES_ID</string>
    <key>CFBundleExecutable</key><string>TetherFiles</string>
    <key>CFBundlePackageType</key><string>XPC!</string>
    <key>CFBundleShortVersionString</key><string>0.0.0</string>
    <key>CFBundleVersion</key><string>0</string>
    <key>LSMinimumSystemVersion</key><string>26.0</string>
    <key>NSExtension</key>
    <dict>
        <key>NSExtensionPointIdentifier</key><string>com.apple.fileprovider-nonui</string>
        <key>NSExtensionPrincipalClass</key><string>TetherFiles.FileProviderExtension</string>
        <key>NSExtensionFileProviderSupportsEnumeration</key><true/>
    </dict>
</dict>
</plist>
PLIST

  entitlements=$(mktemp)
  cat > "$entitlements" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>com.apple.application-identifier</key><string>$team.$TETHER_FILES_ID</string>
    <key>com.apple.developer.team-identifier</key><string>$team</string>
    <key>com.apple.security.app-sandbox</key><true/>
    <key>com.apple.security.network.client</key><true/>
    <key>keychain-access-groups</key><array><string>$team.$TETHER_BUNDLE_ID</string></array>
    <key>com.apple.security.get-task-allow</key><true/>
</dict>
</plist>
PLIST
  identity=$(signing_identity "$profile") || { rm -rf "$appex" "$entitlements"; return 1; }
  cp "$profile" "$contents/embedded.provisionprofile" || { rm -rf "$appex" "$entitlements"; return 1; }
  codesign --force --sign "$identity" --entitlements "$entitlements" "$appex" >&2 \
    || { rm -rf "$appex" "$entitlements"; return 1; }
  rm -f "$entitlements"
}
