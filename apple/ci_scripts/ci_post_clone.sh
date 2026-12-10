#!/bin/bash
set -euo pipefail
cd "$CI_PRIMARY_REPOSITORY_PATH"
export PATH="$HOME/.cargo/bin:/opt/homebrew/bin:$PATH"
if ! command -v rustup >/dev/null; then
  brew install rustup
  export PATH="$(brew --prefix rustup)/bin:$PATH"
fi
rustup toolchain install
rustup target add aarch64-apple-ios
# GPUI compiles and links its Metal shaders for both archive platforms.
if ! xcrun --sdk macosx metal --version >/dev/null 2>&1; then
  xcodebuild -downloadComponent MetalToolchain
fi
