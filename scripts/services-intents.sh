# Shortcuts' actions that run in the app (Decisions/0037), sourced by
# build-app.sh and build-ios-app.sh.
#
# They are types of the Apple services library (`apple/`), which the app
# loads at launch. Xcode is not what builds it, so this does what Xcode
# would for an app target: the compiler gathers the intents' constant
# values, and the metadata processor writes the Metadata.appintents the
# system reads from the app's bundle.

# embed_services_intents <macOS|iOS> <sdk> <target triple> <bundle resources>
embed_services_intents() {
  local family="$1" sdk="$2" target="$3" output="$4" work sdk_root toolchain xcode
  local sources=("$(pwd -P)"/apple/Sources/CordisDesktopServices/*.swift)
  work=$(mktemp -d)
  printf '%s' '["AppIntent","AppEntity","AppEnum","AppIntentsPackage","AppShortcutsProvider","DynamicOptionsProvider","EntityQuery","TransientEntity"]' \
    > "$work/protocols.json"
  # Compiled for its constants alone; the library itself is SwiftPM's.
  xcrun --sdk "$sdk" swiftc -parse-as-library -wmo -module-name CordisDesktopServices \
    -target "$target" -emit-const-values-path "$work/services.swiftconstvalues" \
    -Xfrontend -const-gather-protocols-file -Xfrontend "$work/protocols.json" \
    -c "${sources[@]}" -o "$work/services.o" >&2 \
    || { rm -rf "$work"; return 1; }
  printf '%s\n' "${sources[@]}" > "$work/sources.txt"
  echo "$work/services.swiftconstvalues" > "$work/constants.txt"
  sdk_root=$(xcrun --sdk "$sdk" --show-sdk-path)
  toolchain=$(dirname "$(dirname "$(dirname "$(xcrun --find swiftc)")")")
  xcode=$(xcodebuild -version | awk '/Build version/ { print $3 }')
  rm -rf "$output/Metadata.appintents"
  xcrun appintentsmetadataprocessor --force --no-app-shortcuts-localization \
    --output "$output" --toolchain-dir "$toolchain" --module-name CordisDesktopServices \
    --sdk-root "$sdk_root" --xcode-version "$xcode" --platform-family "$family" \
    --deployment-target 26.0 --target-triple "$target" \
    --source-file-list "$work/sources.txt" --swift-const-vals-list "$work/constants.txt" \
    >"$work/processor.log" 2>&1 || { cat "$work/processor.log" >&2; rm -rf "$work"; return 1; }
  rm -rf "$work"
  [[ -f "$output/Metadata.appintents/extract.actionsdata" ]] \
    || { echo "Shortcuts metadata is missing." >&2; return 1; }
}
