#!/bin/sh
# Installs naia-wake-cli on Linux or macOS, without sudo. Run it again to update.
#
#   NAIA_VERSION      version to install, in the form vX.Y.Z (default: the latest)
#   NAIA_INSTALL_DIR  target folder (default: ~/.local/bin)
#   GITHUB_TOKEN      optional GitHub token; if set, the files are read through the GitHub API
set -eu

REPO=ABA-Developer/naia-wake-sdk
API=https://api.github.com/repos/$REPO/releases
PUBLIC=https://github.com/$REPO/releases

fail() {
  echo "install.sh: $*" >&2
  exit 1
}

# Every curl call goes through here. The token is passed on stdin, because other users of this computer can read program
# arguments. When GitHub redirects to its storage server, curl does not send the token along.
fetch() { # URL, content type, target file
  if [ -n "$token" ]; then
    printf 'header = "Authorization: Bearer %s"\n' "$token"
  fi | curl --config - --proto '=https' -fsSL --retry 3 -H "Accept: $2" -o "$3" "$1"
}

platform() {
  os=$(uname -s)
  arch=$(uname -m)
  case $os in
    Linux) os=linux ;;
    Darwin)
      os=macos
      # A terminal running under Rosetta claims to be x86_64 on an Apple silicon Mac.
      [ "$(sysctl -n sysctl.proc_translated 2>/dev/null)" != 1 ] || arch=arm64
      ;;
    MINGW* | MSYS* | CYGWIN*) fail 'Windows is not supported. Run this command inside WSL' ;;
    *) fail "$os is not supported (only Linux and macOS)" ;;
  esac
  # The program is static, so a 64-bit kernel can run the arm64 version even when the rest of the OS is 32-bit.
  case $os-$arch in
    *-x86_64 | *-amd64) arch=x64 ;;
    *-aarch64 | *-arm64) arch=arm64 ;;
    linux-armv7* | linux-armv8l) arch=armv7 ;;
    *) fail "processor $arch on $os is not supported" ;;
  esac
  echo "$os-$arch"
}

# API address of a file in the release. A quote inside JSON text always follows a backslash, so the release notes cannot
# pass themselves off as a "url" or a "name".
asset_url() { # file name
  # shellcheck disable=SC2020 # each character really is replaced by a newline
  tr ',{}[]' '\n\n\n\n\n' < "$tmp/release.json" | awk -F'"' -v want="$1" '
    /^[ \t]*"url"[ \t]*:/ && $4 ~ /\/releases\/assets\/[0-9]+$/ { url = $4 }
    /^[ \t]*"name"[ \t]*:/ && $4 == want { print url; exit }'
}

download() { # file name
  if [ -n "$token" ]; then
    url=$(asset_url "$1")
    [ -n "$url" ] || fail "release $label has no file named $1"
    fetch "$url" application/octet-stream "$tmp/$1" || fail "could not download $1"
  else
    [ -n "$version" ] && url=$PUBLIC/download/$version/$1 || url=$PUBLIC/latest/download/$1
    fetch "$url" '*/*' "$tmp/$1" ||
      fail "could not download $1 from release $label. Check the version and your internet connection"
  fi
}

sha256() {
  if command -v sha256sum >/dev/null; then sha256sum "$1"; else shasum -a 256 "$1"; fi | cut -d' ' -f1
}

main() {
  command -v curl >/dev/null || fail 'curl not found'
  file=naia-wake-cli-$(platform)
  dir=${NAIA_INSTALL_DIR:-$HOME/.local/bin}
  version=${NAIA_VERSION:-}
  case $version in '' | v*) ;; *) version=v$version ;; esac
  label=${version:-latest}

  token=${GITHUB_TOKEN:-}
  case $token in *[!A-Za-z0-9._-]*) fail 'GITHUB_TOKEN does not contain a GitHub token' ;; esac

  tmp=$(mktemp -d)
  new=
  trap 'rm -rf "$tmp" ${new:+"$new"}' EXIT
  trap 'exit 1' HUP INT TERM

  echo "Downloading $file ($label)"
  if [ -n "$token" ]; then
    [ -n "$version" ] && url=$API/tags/$version || url=$API/latest
    fetch "$url" application/vnd.github+json "$tmp/release.json" ||
      fail "could not read release $label. Check the version and GITHUB_TOKEN, or unset GITHUB_TOKEN to go without it"
  fi
  download SHA256SUMS
  download "$file"

  want=$(awk -v file="$file" '$2 == file { print $1 }' "$tmp/SHA256SUMS")
  [ -n "$want" ] || fail "$file is not listed in SHA256SUMS"
  [ "$(sha256 "$tmp/$file")" = "$want" ] ||
    fail "the checksum of $file does not match, so it was not installed. Try again"

  # Prepared in the target folder and then swapped in one step, so that a running program is not disturbed.
  mkdir -p "$dir"
  new=$(mktemp "$dir/.naia-wake-cli.XXXXXX")
  cp "$tmp/$file" "$new"
  chmod 755 "$new"
  installed=$("$new" --version) || fail "$file does not run on this computer"
  mv -f "$new" "$dir/naia-wake-cli"
  new=

  echo "Installed: $installed"
  echo "Location: $dir/naia-wake-cli"
  found=$(command -v naia-wake-cli) || found=
  if [ -z "$found" ]; then
    echo "Add the folder to your PATH, for example in ~/.profile or ~/.zshrc:"
    echo "  export PATH=\"$dir:\$PATH\""
  elif [ "$found" != "$dir/naia-wake-cli" ]; then
    echo "Note: the command naia-wake-cli still points to $found"
  fi
  case $file in
    *-linux-*) command -v arecord >/dev/null || echo 'The microphone needs arecord: sudo apt install alsa-utils' ;;
  esac
}

# Called on the last line, so that a script cut off during download never runs halfway.
main
