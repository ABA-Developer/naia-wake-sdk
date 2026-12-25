#!/usr/bin/env bash
# Builds the native libraries and copies the model for the Python package. Needs `rustup` and `uv`.
# The macOS libraries are the same as Flutter's, so run `scripts/build-flutter.sh apple` first.
set -euo pipefail
cd "$(dirname "$0")/.."

GLIBC=2.17 # same as manylinux2014: Ubuntu 14.04, Debian 8, RHEL 7, and later
out=bindings/python/src/naia_wake
target=${CARGO_TARGET_DIR:-target}
remap="--remap-path-prefix=$PWD=. --remap-path-prefix=$(rustc --print sysroot)/lib/rustlib/src/rust=/rust"

build() { # target, folder, RUSTFLAGS
  rustup target add "$1"
  RUSTFLAGS="$remap $3" uvx --from cargo-zigbuild==0.25.1 --with ziglang==0.17.1 \
    cargo-zigbuild build --release --locked -p naia-wake-ffi --target "$1.$GLIBC"
  mkdir -p "$out/lib/$2" # macOS has no `install -D`
  install -m 755 "$target/$1/release/libnaia_wake.so" "$out/lib/$2/"
}

build x86_64-unknown-linux-gnu linux-x64 ""
build aarch64-unknown-linux-gnu linux-arm64 ""
build armv7-unknown-linux-gnueabihf linux-armv7 "-C target-feature=+neon"
for name in macos-arm64 macos-x64; do
  mkdir -p "$out/lib/$name"
  install -m 755 "bindings/flutter/prebuilt/$name/libnaia_wake.dylib" "$out/lib/$name/"
done
install -m 644 models/naia-wake.naia "$out/"
cat LICENSE.md NOTICE LICENSES/Apache-2.0.txt > bindings/python/LICENSE
wc -c "$out"/lib/*/*
