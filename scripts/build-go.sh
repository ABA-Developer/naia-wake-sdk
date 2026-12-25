#!/usr/bin/env bash
# Builds the WASM engine and copies the model for the Go package. The result is committed, so users only need `go get`.
set -euo pipefail
cd "$(dirname "$0")/.."

# Removes the paths of the build machine from the result, so the bytes are the same on any machine.
rust_src="$(rustc --print sysroot)/lib/rustlib/src/rust"
RUSTFLAGS="-C target-feature=+simd128 --remap-path-prefix=$PWD=. --remap-path-prefix=$rust_src=/rust" \
  cargo build --locked --release -j4 --target wasm32-unknown-unknown -p naia-wake-ffi

out=bindings/go
install -m 644 "${CARGO_TARGET_DIR:-target}/wasm32-unknown-unknown/release/naia_wake.wasm" "$out/naia_wake.wasm"
install -m 644 models/naia-wake.naia "$out/naia-wake.naia"
cat LICENSE.md NOTICE LICENSES/Apache-2.0.txt > "$out/LICENSE" # `go mod vendor` copies it along
ls -l "$out/naia_wake.wasm" "$out/naia-wake.naia"
