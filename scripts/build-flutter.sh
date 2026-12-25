#!/usr/bin/env bash
# Builds the native libraries and copies the model for the Flutter package.
# Usage: scripts/build-flutter.sh [linux] [android] [apple]
# android needs the NDK (ANDROID_NDK_HOME, or ANDROID_HOME with ndk/ inside). Everything works on Linux or macOS.
set -euo pipefail
cd "$(dirname "$0")/.."

out=bindings/flutter/prebuilt
target_dir=${CARGO_TARGET_DIR:-target}
# Without this, paths of the build machine end up in the libraries.
remap="--remap-path-prefix=$(rustc --print sysroot)/lib/rustlib/src/rust=/rust"

# build <file name> <folder>=<rust target>...
build() {
  local file=$1 pair targets=()
  shift
  for pair in "$@"; do targets+=(--target "${pair#*=}"); done
  # One call for all targets, so that they are built in parallel.
  cargo build -j4 --release --locked -p naia-wake-ffi "${targets[@]}"
  for pair in "$@"; do
    mkdir -p "$out/${pair%%=*}"
    cp "$target_dir/${pair#*=}/release/$file" "$out/${pair%%=*}/$file"
  done
}

linux() {
  CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS="$remap" \
    build libnaia_wake.so linux-x64=x86_64-unknown-linux-gnu
}

android() {
  local ndk=${ANDROID_NDK_HOME:-}
  if [ -z "$ndk" ]; then
    : "${ANDROID_HOME:?set ANDROID_HOME or ANDROID_NDK_HOME}"
    ndk=$(find "$ANDROID_HOME/ndk" -mindepth 1 -maxdepth 1 | sort -V | tail -1)
  fi
  local bin
  bin=$(echo "$ndk"/toolchains/llvm/prebuilt/*/bin)
  # Google Play requires 16 KB segment alignment for devices with 16 KB memory pages.
  local flags="$remap -C link-arg=-Wl,-z,max-page-size=16384"

  # API 24 is the lowest level that Flutter 3.38 supports.
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$bin/aarch64-linux-android24-clang"
  export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_LINKER="$bin/armv7a-linux-androideabi24-clang"
  export CARGO_TARGET_X86_64_LINUX_ANDROID_LINKER="$bin/x86_64-linux-android24-clang"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="$flags"
  export CARGO_TARGET_ARMV7_LINUX_ANDROIDEABI_RUSTFLAGS="$flags -C target-feature=+neon"
  export CARGO_TARGET_X86_64_LINUX_ANDROID_RUSTFLAGS="$flags"
  build libnaia_wake.so \
    android-arm64=aarch64-linux-android \
    android-arm=armv7-linux-androideabi \
    android-x64=x86_64-linux-android
}

# Linked with Rust's own ld64.lld and the symbol lists in scripts/apple-sdk, so neither Xcode nor macOS is needed.
apple() {
  local lld flags
  lld=$(rustc --print sysroot)/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/rust-lld
  flags="$remap -C linker=$lld -C linker-flavor=ld64.lld"
  # -S drops the debug info, which contains the build time and would make every build different.
  flags+=" -C link-arg=-S"
  # Flutter replaces the install name with a longer one, so the header needs spare room.
  flags+=" -C link-arg=-headerpad_max_install_names"
  flags+=" -C link-arg=-install_name -C link-arg=@rpath/libnaia_wake.dylib"
  SDKROOT="$PWD/scripts/apple-sdk" IPHONEOS_DEPLOYMENT_TARGET=13.0 MACOSX_DEPLOYMENT_TARGET=11.0 RUSTFLAGS="$flags" \
    build libnaia_wake.dylib \
    ios-arm64=aarch64-apple-ios \
    ios-sim-arm64=aarch64-apple-ios-sim \
    ios-sim-x64=x86_64-apple-ios \
    macos-arm64=aarch64-apple-darwin \
    macos-x64=x86_64-apple-darwin
}

[ $# -gt 0 ] || { sed -n '2,4s/^# //p' "$0" >&2; exit 1; }
for platform in "$@"; do
  case $platform in
    linux | android | apple) ;;
    *) echo "unknown platform: $platform (choose linux, android, or apple)" >&2; exit 1 ;;
  esac
done

mkdir -p bindings/flutter/assets
cp models/naia-wake.naia bindings/flutter/assets/
# Flutter shows this file on the licence page of the app.
cat LICENSE.md NOTICE LICENSES/Apache-2.0.txt > bindings/flutter/LICENSE
for platform in "$@"; do "$platform"; done
wc -c "$out"/*/*
