#!/usr/bin/env bash
# Required checks before every commit. The Linux x64 job in CI runs the same script.
set -euo pipefail
cd "$(dirname "$0")/.."

step() { printf '\n== %s\n' "$*"; "$@"; }

# In CI every tool must be present, so a skipped part counts as a failure.
skip() {
  printf '\n== SKIPPED: %s\n' "$*"
  skipped=$((skipped + 1))
  [ -z "${CI:-}" ]
}
skipped=0

step cargo fmt --all --check
step cargo clippy --workspace --all-targets --locked -- -D warnings
step cargo test --release --workspace --locked
RUSTDOCFLAGS='-D warnings' step cargo doc --workspace --no-deps --locked

if [ ! -d "$(rustc --print sysroot)/lib/rustlib/wasm32-unknown-unknown" ]; then
  skip 'Go, the target is not installed (rustup target add wasm32-unknown-unknown)'
elif ! command -v go >/dev/null; then
  skip 'Go, the go command is missing'
else
  step bash scripts/build-go.sh
  step go -C bindings/go vet ./...
  CGO_ENABLED=0 step go -C bindings/go test ./...
  # The WASM bytes can differ between Rust versions, so this is only a reminder.
  git diff --quiet -- bindings/go/naia_wake.wasm ||
    echo 'Note: the engine in bindings/go has changed. scripts/release.sh will rebuild every package.'
fi

if ! command -v npm >/dev/null; then
  skip 'Node.js, the npm command is missing'
else
  step npm test
fi

# Bun and Node.js run the same code, so Node.js alone is enough in CI.
if command -v bun >/dev/null; then
  step bun test bindings/node/test
else
  printf '\n== SKIPPED: Bun, the bun command is missing\n'
fi

# Uses the committed libraries. After an engine change, run scripts/build-python.sh first.
if ! command -v python3 >/dev/null; then
  skip 'Python, the python3 command is missing'
else
  PYTHONPATH=bindings/python/src step python3 -m unittest discover -s bindings/python/tests
fi

# The CI runner has no Flutter, so this part only runs on machines that have it.
if command -v flutter >/dev/null; then
  (cd bindings/flutter && step flutter analyze && step flutter test && cd example && step flutter test)
else
  printf '\n== SKIPPED: Flutter, the flutter command is missing\n'
fi

printf '\nDone, %d required parts skipped.\n' "$skipped"
