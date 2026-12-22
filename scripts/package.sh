#!/usr/bin/env bash
# Package Ferry for one target. Requires a machine with the matching NSH
# runtime component, platform SDKs, and signing credentials for signed builds.
#
#   scripts/package.sh macos
#   scripts/package.sh ios-simulator
#   scripts/package.sh linux
#   scripts/package.sh windows
#   scripts/package.sh android
#   scripts/package.sh web
set -euo pipefail
cd "$(dirname "$0")/.."

TARGET="${1:-macos}"
OUT="${FERRY_OUT:-dist/$TARGET}"
APP_ID="${FERRY_APP_ID:-com.zh.ferry}"
VERSION="${FERRY_VERSION:-0.1.0}"
BUILD="${FERRY_BUILD:-1}"

ARGS=(package --target "$TARGET" -o "$OUT" --name Ferry --id "$APP_ID" --app-version "$VERSION" --build "$BUILD")

case "$TARGET" in
  macos)
    # Ad hoc signing by default; set FERRY_MACOS_SIGN to a Developer ID for release.
    ARGS+=(--sign "${FERRY_MACOS_SIGN:--}")
    if [[ -n "${FERRY_MACOS_PROFILE:-}" ]]; then ARGS+=(--profile "$FERRY_MACOS_PROFILE"); fi
    ;;
  ios|ios-simulator)
    if [[ -n "${FERRY_IOS_SIGN:-}" ]]; then ARGS+=(--sign "$FERRY_IOS_SIGN"); fi
    if [[ -n "${FERRY_IOS_PROFILE:-}" ]]; then ARGS+=(--profile "$FERRY_IOS_PROFILE"); fi
    ;;
  android)
    if [[ -n "${FERRY_ANDROID_KEYSTORE:-}" ]]; then ARGS+=(--keystore "$FERRY_ANDROID_KEYSTORE"); fi
    ;;
  windows)
    if [[ -n "${FERRY_WINDOWS_CERT:-}" ]]; then ARGS+=(--sign "$FERRY_WINDOWS_CERT"); fi
    ;;
esac

nsh "${ARGS[@]}"
echo "Packaged $TARGET into $OUT"
