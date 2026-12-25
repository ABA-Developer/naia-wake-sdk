#!/usr/bin/env bash
# Builds naia-wake-cli for Linux (static) and macOS into dist/, with the licences and SHA256SUMS.
# Needs `rustup` and `uv`. Everything works on Linux or macOS, without Xcode.
set -euo pipefail
cd "$(dirname "$0")/.."

linux=(
  linux-x64=x86_64-unknown-linux-musl
  linux-arm64=aarch64-unknown-linux-musl     # includes Raspberry Pi 3 and later, and Zero 2
  linux-armv7=armv7-unknown-linux-musleabihf # 32-bit OS; ARMv6 (Raspberry Pi 1 and the first Zero) is not supported
)
macos=(
  macos-arm64=aarch64-apple-darwin
  macos-x64=x86_64-apple-darwin
)

target_dir=${CARGO_TARGET_DIR:-target}
sysroot=$(rustc --print sysroot)
# Removes the paths of the build machine from the result.
remap="--remap-path-prefix=$PWD=. --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
remap+=" --remap-path-prefix=$sysroot/lib/rustlib/src/rust=/rust"

build() { # <name>=<rust target>...
  local pair targets=()
  for pair in "$@"; do targets+=(--target "${pair#*=}"); done
  rustup target add "${@#*=}"
  # `ring` contains C and assembly, so zig serves as the C compiler for every target.
  uvx --from cargo-zigbuild==0.25.1 --with ziglang==0.17.1 \
    cargo-zigbuild build --release --locked -p naia-wake-cli "${targets[@]}"
  for pair in "$@"; do
    cp "$target_dir/${pair#*=}/release/naia-wake-cli" "dist/naia-wake-cli-${pair%%=*}"
  done
}

rm -rf dist # everything in it is uploaded to Releases, so no files with old names may remain
mkdir -p dist

CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="$remap" \
CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUSTFLAGS="$remap" \
CARGO_TARGET_ARMV7_UNKNOWN_LINUX_MUSLEABIHF_RUSTFLAGS="$remap -C target-feature=+neon" \
  build "${linux[@]}"

# Linked with Rust's own ld64.lld and the symbol lists in scripts/apple-sdk, like the Flutter libraries.
lld=$sysroot/lib/rustlib/$(rustc -vV | sed -n 's/^host: //p')/bin/rust-lld
# -S drops the debug info, which contains the build time and would make every build different.
flags="$remap -C linker=$lld -C linker-flavor=ld64.lld -C link-arg=-S"
SDKROOT="$PWD/scripts/apple-sdk" MACOSX_DEPLOYMENT_TARGET=11.0 \
CARGO_TARGET_AARCH64_APPLE_DARWIN_RUSTFLAGS="$flags" CARGO_TARGET_X86_64_APPLE_DARWIN_RUSTFLAGS="$flags" \
  build "${macos[@]}"
python3 scripts/apple-sdk/verify.py dist/naia-wake-cli-macos-*

python3 scripts/licenses.py "${linux[@]#*=}" "${macos[@]#*=}" > dist/naia-wake-cli-licenses.txt
cp crates/naia-wake-cli/systemd/naia-wake-cli.service dist/
(cd dist && shasum -a 256 naia-wake-cli* > SHA256SUMS) # used by install.sh
ls -l dist
