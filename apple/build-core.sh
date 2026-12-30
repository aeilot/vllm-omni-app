#!/bin/sh
# Builds the Rust core for Apple silicon and generates its Swift bindings.
# Run it before opening the package, and again whenever the Rust code changes.
#
#   apple/build-core.sh          macOS, iOS and the iOS simulator
#   apple/build-core.sh macos    macOS only, which is quicker
set -eu
cd "$(dirname "$0")/.."

# Keep these in step with Package.swift.
export MACOSX_DEPLOYMENT_TARGET=14.0
export IPHONEOS_DEPLOYMENT_TARGET=17.0

case "${1:-all}" in
    all) targets="aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim" ;;
    macos) targets="aarch64-apple-darwin" ;;
    *) echo "usage: $0 [all|macos]" >&2; exit 2 ;;
esac

set --
for target in $targets; do
    set -- "$@" --target "$target"
done
cargo build --package omni-ffi --lib --release --locked "$@"

library=target/aarch64-apple-darwin/release/libomni_ffi.a
build=apple/.build-core
rm -rf "$build"
mkdir -p "$build/headers" apple/Sources/OmniCore/Generated
cargo build --package omni-ffi --features bindgen --bin uniffi-bindgen-swift --locked
bindgen=target/debug/uniffi-bindgen-swift
"$bindgen" "$library" apple/Sources/OmniCore/Generated --swift-sources
"$bindgen" "$library" "$build/headers" --headers
"$bindgen" "$library" "$build/headers" --modulemap \
    --module-name OmniCoreFFI --modulemap-filename module.modulemap

set --
for target in $targets; do
    set -- "$@" -library "target/$target/release/libomni_ffi.a" -headers "$build/headers"
done
xcodebuild -create-xcframework "$@" -output "$build/OmniCoreFFI.xcframework"
