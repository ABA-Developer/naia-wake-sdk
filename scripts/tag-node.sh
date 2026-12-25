#!/usr/bin/env bash
# Creates the tag node-vX.Y.Z, which contains only the Node.js and Bun package. Called by scripts/release.sh.
# Bun installs the whole commit and ignores the `files` list, so from a normal tag it would copy the entire repo.
set -euo pipefail
cd "$(dirname "$0")/.."

version=$(node -p 'require("./package.json").version')
git_dir=$(git rev-parse --absolute-git-dir)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

npm pack --silent --pack-destination "$tmp" >/dev/null
tar xzf "$tmp"/*.tgz -C "$tmp"
# A temporary index, so that the working folder and staged files are left alone.
export GIT_INDEX_FILE=$tmp/index
git -C "$tmp/package" --git-dir="$git_dir" --work-tree=. add --all --force .
commit=$(git commit-tree "$(git write-tree)" -m "Node.js and Bun package v$version")
git tag -a "node-v$version" -m "Node.js and Bun package v$version" "$commit"
