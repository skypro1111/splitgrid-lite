#!/usr/bin/env bash
# Builds `crates/sg-remote-core` for Android (and optionally generates Swift bindings for iOS).
#
# Usage:
#   scripts/build-mobile-core.sh              # Build Android arm64-v8a + x86_64 .so & Kotlin UniFFI bindings
#   scripts/build-mobile-core.sh --release    # Release profile for Android .so
#   scripts/build-mobile-core.sh --ios        # Also generate Swift UniFFI bindings into ios/SplitGridKit/Generated/
#   scripts/build-mobile-core.sh --ios-only   # Only generate Swift UniFFI bindings (skip Android NDK build)

set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE="debug"
BUILD_ANDROID=1
BUILD_IOS=0

for arg in "$@"; do
  case "$arg" in
    --release) PROFILE="release" ;;
    --ios) BUILD_IOS=1 ;;
    --ios-only) BUILD_ANDROID=0; BUILD_IOS=1 ;;
    -h|--help)
      sed -n '2,9p' "$0" | sed 's/^# \{0,1\}//'
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 1
      ;;
  esac
done

CARGO_PROFILE_FLAG=()
if [[ "$PROFILE" == "release" ]]; then
  CARGO_PROFILE_FLAG=(--release)
fi

# Build host dylib once so `uniffi-bindgen` can inspect the UniFFI metadata cleanly.
echo "==> Building host sg-remote-core ($PROFILE) for UniFFI metadata..."
cargo build -p sg-remote-core --lib ${CARGO_PROFILE_FLAG[@]+"${CARGO_PROFILE_FLAG[@]}"}

case "$(uname -s)" in
  Darwin) HOST_LIB="target/${PROFILE}/libsg_remote_core.dylib" ;;
  Linux)  HOST_LIB="target/${PROFILE}/libsg_remote_core.so" ;;
  *)      echo "Unsupported host OS: $(uname -s)" >&2; exit 1 ;;
esac

if [[ ! -f "$HOST_LIB" ]]; then
  echo "Expected host library not found at $HOST_LIB" >&2
  exit 1
fi

if [[ "$BUILD_ANDROID" -eq 1 ]]; then
  export ANDROID_HOME="${ANDROID_HOME:-$HOME/Library/Android/sdk}"
  if [[ -z "${ANDROID_NDK_HOME:-}" ]]; then
    if [[ -d "$ANDROID_HOME/ndk/28.1.13356709" ]]; then
      export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/28.1.13356709"
    elif [[ -d "$ANDROID_HOME/ndk" ]]; then
      LATEST_NDK="$(ls -1 "$ANDROID_HOME/ndk" | sort -V | tail -n 1)"
      export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$LATEST_NDK"
    fi
  fi

  if [[ -z "${ANDROID_NDK_HOME:-}" || ! -d "$ANDROID_NDK_HOME" ]]; then
    echo "Android NDK not found. Set ANDROID_NDK_HOME or install NDK under \$ANDROID_HOME/ndk." >&2
    exit 1
  fi

  JNI_OUT="android/core/src/main/jniLibs"
  KOTLIN_OUT="android/core/src/main/java"
  mkdir -p "$JNI_OUT" "$KOTLIN_OUT"

  echo "==> Cross-compiling Android .so (arm64-v8a, x86_64) [$PROFILE]..."
  cargo ndk \
    -t arm64-v8a \
    -t x86_64 \
    -o "$JNI_OUT" \
    build -p sg-remote-core --lib ${CARGO_PROFILE_FLAG[@]+"${CARGO_PROFILE_FLAG[@]}"}

  echo "==> Generating Kotlin UniFFI bindings into $KOTLIN_OUT..."
  cargo run -p sg-remote-core --bin uniffi-bindgen -- generate \
    --library "$HOST_LIB" \
    --language kotlin \
    --out-dir "$KOTLIN_OUT"
fi

if [[ "$BUILD_IOS" -eq 1 ]]; then
  SWIFT_OUT="ios/SplitGridKit/Generated"
  mkdir -p "$SWIFT_OUT"

  echo "==> Generating Swift UniFFI bindings into $SWIFT_OUT..."
  cargo run -p sg-remote-core --bin uniffi-bindgen -- generate \
    --library "$HOST_LIB" \
    --language swift \
    --out-dir "$SWIFT_OUT"
fi

echo "==> Done."
