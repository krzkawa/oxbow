#!/usr/bin/env bash
# Builds the Shields library with the Android NDK: shields.sh <arm64|x64> <target file>
set -euo pipefail
case $1 in arm64) triple=aarch64-linux-android ;; x64) triple=x86_64-linux-android ;; esac
cd "$(dirname "$0")/.."
rustup target add $triple
var=CARGO_TARGET_$(tr 'a-z-' 'A-Z_' <<< $triple)
export "${var}_LINKER=${ANDROID_NDK_LATEST_HOME:?}/toolchains/llvm/prebuilt/linux-x86_64/bin/${triple}29-clang"
# Phones with 16 KB memory pages need the segments aligned to that.
export "${var}_RUSTFLAGS=-Clink-arg=-Wl,-z,max-page-size=16384,-soname,liboxbow_shields.so"
cargo build --release --locked -p oxbow-shields-android --target $triple
install -D target/$triple/release/liboxbow_shields.so "$2"
