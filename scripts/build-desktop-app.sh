#!/usr/bin/env bash
# Compatibility entry point for the macOS app build.
exec "$(dirname "$0")/build-app.sh" "$@"
