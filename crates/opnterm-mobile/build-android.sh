#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Builds libopnterm_mobile.so for Android and generates its Kotlin bindings.
#
# Usage: crates/opnterm-mobile/build-android.sh <jniLibs-dir> <kotlin-dir> [release|debug]
# Needs: the Android NDK (ANDROID_NDK_HOME), cargo-ndk, and the Rust targets
# aarch64-linux-android and x86_64-linux-android.
set -euo pipefail

JNI="$1"
KOTLIN="$2"
PROFILE="${3:-release}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
MIN_SDK=26

cd "$ROOT"
flags=()
[ "$PROFILE" = release ] && flags+=(--release)
cargo ndk -t arm64-v8a -t x86_64 -P "$MIN_SDK" -o "$JNI" \
  build "${flags[@]}" -p opnterm-mobile --lib

# Bindings come from the built library (proc-macro UniFFI). Host build of the
# generator; it only reads the library's metadata.
cargo run --quiet -p opnterm-mobile --bin uniffi-bindgen -- generate \
  --library "$JNI/arm64-v8a/libopnterm_mobile.so" \
  --language kotlin --no-format --out-dir "$KOTLIN"
echo "built: $(ls "$JNI"/*/libopnterm_mobile.so | tr '\n' ' ')"
