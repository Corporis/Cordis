#!/bin/bash
set -euo pipefail
cd "$(dirname "$0")/../.."
export PATH="$HOME/.cargo/bin:/opt/homebrew/opt/rustup/bin:/opt/homebrew/bin:/usr/bin:/bin:/usr/sbin:/sbin:$PATH"
# SwiftPM and Cargo select SDKs for both host tools and target binaries.
unset SDKROOT MACOSX_DEPLOYMENT_TARGET IPHONEOS_DEPLOYMENT_TARGET
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}"
case "$PLATFORM_NAME" in
  macosx)
    triple=aarch64-apple-darwin
    export SDKROOT="$(xcrun --sdk macosx --show-sdk-path)"
    ;;
  iphoneos) triple=aarch64-apple-ios ;;
  iphonesimulator) triple=aarch64-apple-ios-sim ;;
  *) echo "Unsupported platform $PLATFORM_NAME" >&2; exit 1 ;;
esac
export IPHONEOS_DEPLOYMENT_TARGET=26.0 MACOSX_DEPLOYMENT_TARGET=26.0

case "$1" in
  files)
    cargo build --locked --release -p cordis-file-provider --target "$triple"
    cp "$CARGO_TARGET_DIR/$triple/release/libcordis_file_provider.a" "$DERIVED_FILE_DIR/"
    ;;
  privacy)
    source scripts/bundle.sh
    write_privacy_manifest "$TARGET_BUILD_DIR/$UNLOCALIZED_RESOURCES_FOLDER_PATH"
    ;;
  app)
    config=$(printf '%s' "$CONFIGURATION" | tr '[:upper:]' '[:lower:]')
    export CORDIS_BUILD="$CURRENT_PROJECT_VERSION" CORDIS_VERSION="$MARKETING_VERSION"
    if [[ "$config" == release ]]; then
      export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only
      export CARGO_PROFILE_RELEASE_STRIP=none
      export CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed
    fi
    stage="$TARGET_TEMP_DIR/HostBundle"
    if [[ "$PLATFORM_NAME" == macosx ]]; then
      CORDIS_TEAM='' ./scripts/build-app.sh --sandbox --config "$config" --output-dir "$stage"
      app="$stage/Cordis.app"
      plist="$app/Contents/Info.plist"
      dsym="$CARGO_TARGET_DIR/$config/cordis-desktop.dSYM"
      helper="$app/Contents/MacOS/cordis-askpass"
      library="$app/Contents/Frameworks/libCordisDesktopServices.dylib"
    else
      args=()
      if [[ "$PLATFORM_NAME" == iphoneos ]]; then args=(--device); fi
      CORDIS_XCODE_HOST_ONLY=1 ./scripts/build-ios-app.sh --config "$config" --output-dir "$stage" \
        --team "$DEVELOPMENT_TEAM" ${args[@]+"${args[@]}"}
      app="$stage/Cordis-iOS.app"
      plist="$app/Info.plist"
      # Xcode writes UIDeviceFamily from the target's build setting.
      plutil -remove UIDeviceFamily "$plist"
      dsym="$CARGO_TARGET_DIR/$triple/$config/cordis-desktop.dSYM"
      library="$app/Frameworks/CordisDesktopServices.framework"
    fi
    if [[ -n "${EXPANDED_CODE_SIGN_IDENTITY:-}" ]]; then
      codesign --force --sign "$EXPANDED_CODE_SIGN_IDENTITY" "$library"
      if [[ "$PLATFORM_NAME" == macosx ]]; then
        codesign --force --sign "$EXPANDED_CODE_SIGN_IDENTITY" --preserve-metadata=entitlements "$helper"
      fi
    fi
    if [[ "$config" == release ]]; then
      mkdir -p "$DWARF_DSYM_FOLDER_PATH/$DWARF_DSYM_FILE_NAME"
      rsync -aL "$dsym/" "$DWARF_DSYM_FOLDER_PATH/$DWARF_DSYM_FILE_NAME/"
    fi
    cp "$plist" "$DERIVED_FILE_DIR/Cordis-Info.plist"
    mkdir -p "$TARGET_BUILD_DIR/$WRAPPER_NAME"
    rsync -a --exclude='/Contents/Info.plist' --exclude='/Info.plist' \
      --exclude='/Contents/_CodeSignature' --exclude='/_CodeSignature' \
      "$app/" "$TARGET_BUILD_DIR/$WRAPPER_NAME/"
    ;;
  *) echo "Unknown Xcode build step: $1" >&2; exit 2 ;;
esac
