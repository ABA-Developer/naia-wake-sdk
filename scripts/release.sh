#!/usr/bin/env bash
# Prepares a release: aligns the versions, builds every binary, runs the checks, commits, and tags. It never pushes.
#   scripts/release.sh 1.2.0
# Needs rustup, go, node, uv, python3, and the Android NDK (ANDROID_HOME or ANDROID_NDK_HOME). Works on Linux or macOS,
# without Xcode.
set -euo pipefail
cd "$(dirname "$0")/.."

version=${1:-}
# Version 2 needs a new Go module path (ending in /v2), so this script is not enough for it.
[[ $version =~ ^1\.[0-9]+\.[0-9]+$ ]] || { echo 'usage: scripts/release.sh 1.Y.Z' >&2; exit 1; }
[ -z "$(git status --porcelain)" ] || { echo 'there are uncommitted changes' >&2; exit 1; }
# Users fetch install.sh from main, so a tag must never be published without main moving along.
[ "$(git branch --show-current)" = main ] || { echo 'releases must be made from the main branch' >&2; exit 1; }
for tag in "v$version" "bindings/go/v$version" "node-v$version"; do
  ! git rev-parse -q --verify "refs/tags/$tag" >/dev/null || { echo "tag $tag already exists" >&2; exit 1; }
done

old=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml)
trap 'echo "Failed. Undo with: git restore ." >&2' ERR
manifests=(Cargo.toml apps/demo/src-tauri/Cargo.toml bindings/flutter/pubspec.yaml bindings/python/pyproject.toml
  package.json)
readmes=(README.md bindings/{go,node,python,flutter}/README.md crates/naia-wake{,-cli}/README.md)
ls "${manifests[@]}" "${readmes[@]}" >/dev/null # stop if a file is missing
# Only version lines and tags (v1.2.3), so that a dependency with the same version number stays as it is. In a README,
# write "v1.2" for an older version; "v1.2.3" is always replaced.
OLD=$old NEW=$version perl -pi -e '
  s/^(version(?: =|:) "?|  "version": ")\Q$ENV{OLD}\E/$1$ENV{NEW}/;
  s/\bv\Q$ENV{OLD}\E\b/v$ENV{NEW}/g;
' "${manifests[@]}" "${readmes[@]}"
# The package version and the tag in the install commands must match, so a file left behind stops the release.
for file in "${manifests[@]}"; do
  grep -qE "^(version( =|:)|  \"version\":) \"?${version//./\\.}\"?,?\$" "$file" ||
    { echo "$file does not contain version $version" >&2; false; }
done
if grep -HnoE '\bv1\.[0-9]+\.[0-9]+\b' "${readmes[@]}" | grep -v ":v$version\$" >&2; then
  echo "the READMEs above mention another version, but this release is v$version" >&2
  false
fi
cargo update --quiet --workspace
cargo update --quiet --workspace --manifest-path apps/demo/src-tauri/Cargo.toml

rustup target add wasm32-unknown-unknown aarch64-linux-android armv7-linux-androideabi x86_64-linux-android \
  aarch64-apple-ios aarch64-apple-ios-sim x86_64-apple-ios aarch64-apple-darwin x86_64-apple-darwin
targets=(android apple)
[ "$(uname -sm)" != 'Linux x86_64' ] || targets+=(linux)
bash scripts/build-go.sh
bash scripts/build-flutter.sh "${targets[@]}"
bash scripts/build-python.sh # copies the macOS libraries built by build-flutter.sh
bash scripts/build-cli.sh
bash scripts/check.sh

git add -A
git diff --cached --quiet || git commit -q -m "release v$version"
git tag -a "v$version" -m "NAIA Wake SDK v$version"
git tag -a "bindings/go/v$version" -m "Go package v$version"
bash scripts/tag-node.sh

cat <<EOF

Ready to release. If the engine, fbank, resampler, or model changed, the long parity check in the private training
repository must have passed. Review with \`git show --stat\`, then:
  git push origin main v$version bindings/go/v$version node-v$version
  gh release create v$version dist/* --title v$version --notes '...'
EOF
