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
MIN_SDK=28

cd "$ROOT"
# Phones don't need Rust debug info; it makes the APK hundreds of MB.
export CARGO_PROFILE_DEV_DEBUG=0
flags=()
[ "$PROFILE" = release ] && flags+=(--release)
# The copies from a previous run are stripped (below) and have no UniFFI
# metadata left; cargo-ndk doesn't copy again when Cargo had nothing to
# rebuild, so remove them first.
rm -f "$JNI"/*/libopnterm_mobile.so
cargo ndk -t arm64-v8a -t x86_64 -P "$MIN_SDK" -o "$JNI" \
  build "${flags[@]}" -p opnterm-mobile --lib

# Bindings come from the built library (proc-macro UniFFI). Host build of the
# generator; it only reads the library's metadata.
cargo run --quiet -p opnterm-mobile --bin uniffi-bindgen -- generate \
  --library "$JNI/arm64-v8a/libopnterm_mobile.so" \
  --language kotlin --no-format --out-dir "$KOTLIN"
# Strip symbols only now: UniFFI reads its metadata from them.
STRIP="$(ls "$ANDROID_NDK_HOME"/toolchains/llvm/prebuilt/*/bin/llvm-strip | head -1)"
for so in "$JNI"/*/libopnterm_mobile.so; do
  # Into a new file: cargo-ndk may hard-link the copy to Cargo's own build,
  # which must keep its symbols for the next bindings run.
  "$STRIP" --strip-unneeded "$so" -o "$so.stripped"
  mv -f "$so.stripped" "$so"
done
ls -la "$JNI"/*/libopnterm_mobile.so
