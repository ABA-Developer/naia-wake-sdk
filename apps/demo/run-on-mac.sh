#!/usr/bin/env bash
# Builds and opens the NAIA Wake demo on macOS.
set -euo pipefail
cd "$(dirname "$0")/src-tauri"

fail() {
  printf '%s\n' "$@" >&2
  exit 1
}

[ "$(uname -s)" = Darwin ] || fail 'This script only works on macOS.'

if ! xcode-select -p >/dev/null 2>&1 || ! xcrun --find clang >/dev/null 2>&1; then
  fail 'Xcode Command Line Tools are not installed. Install them with this command, then run the script again:' \
    'xcode-select --install'
fi

if ! command -v cargo >/dev/null 2>&1 || ! command -v rustc >/dev/null 2>&1; then
  # shellcheck disable=SC2016 # a command to copy, not to run here
  fail 'Rust is not installed or not in your PATH. Run these commands, then run the script again:' \
    "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y" \
    'source "$HOME/.cargo/env"'
fi

if ! cargo tauri --version >/dev/null 2>&1; then
  fail 'The Tauri CLI is not installed. Install it with this command, then run the script again:' \
    'cargo install tauri-cli --version "^2" --locked'
fi

echo 'Building the app. The first build can take 5-15 minutes.'
cargo tauri build --bundles app

app='target/release/bundle/macos/NAIA Wake.app'
[ -d "$app" ] || fail "The build finished, but the app was not found: src-tauri/$app"
open "$app"
cat <<'EOF'
NAIA Wake is open.
The first click on "Start listening" asks for microphone access: click Allow.
If the status box does not react, check System Settings → Privacy & Security → Microphone.
EOF
