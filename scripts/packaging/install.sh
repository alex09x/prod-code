#!/bin/sh
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
set -eu

fail() { echo "prod-code: $*" >&2; exit 1; }

case "${1:-client}" in
    client) binary=prod-code ;;
    server) binary=prod-code-server ;;
    *) fail "usage: sh install.sh [client|server]" ;;
esac

case "$(uname -s)-$(uname -m)" in
    Linux-x86_64|Linux-amd64) target=x86_64-unknown-linux-gnu ;;
    Linux-aarch64|Linux-arm64) target=aarch64-unknown-linux-gnu ;;
    Darwin-arm64|Darwin-aarch64) target=aarch64-apple-darwin ;;
    *) fail "supported platforms: GNU/Linux x86_64 or ARM64, macOS Apple Silicon" ;;
esac

repo=https://github.com/alex09x/prod-code
if [ -n "${VERSION:-}" ]; then
    tag=v${VERSION#v}
else
    url=$(curl -fsSL --retry 3 -o /dev/null -w '%{url_effective}' "$repo/releases/latest")
    tag=${url##*/}
fi
printf '%s\n' "$tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail "invalid release tag"
asset=$binary-$target
base=$repo/releases/download/$tag
dest=${PROD_CODE_INSTALL_DIR:-"$HOME/.local/bin"}
mkdir -p "$dest"
tmp=$(mktemp -d "$dest/.prod-code.XXXXXXXX")
trap 'rm -rf "$tmp"' EXIT
trap 'exit 1' HUP INT TERM
curl -fsSL --retry 3 "$base/SHA256SUMS" -o "$tmp/SHA256SUMS"
curl -fsSL --retry 3 "${PROD_CODE_ASSET_URL:-$base/$asset}" -o "$tmp/$binary"
expected=$(awk -v name="$asset" 'NF == 2 && $2 == name {print $1}' "$tmp/SHA256SUMS")
if command -v sha256sum >/dev/null; then
    actual=$(sha256sum < "$tmp/$binary")
else
    actual=$(shasum -a 256 < "$tmp/$binary")
fi
[ "${actual%% *}" = "$expected" ] || fail "missing or mismatched SHA256 for $asset"
if [ "$target" = aarch64-apple-darwin ]; then
    requirement='=anchor apple generic and certificate leaf[subject.OU] = "284V2M3LN9" and certificate leaf[field.1.2.840.113635.100.6.1.13] exists'
    codesign --verify --deep --strict -R "$requirement" "$tmp/$binary"
fi
chmod 755 "$tmp/$binary"
banner=$("$tmp/$binary" --version)
[ "$(printf '%s\n' "$banner" | tail -n 1)" = "$binary ${tag#v}" ] || fail "version mismatch"
[ ! -d "$dest/$binary" ] || fail "destination is a directory"
mv -f "$tmp/$binary" "$dest/$binary"
echo "Installed $binary $tag in $dest"
if [ "$binary" = prod-code ] && [ "${PROD_CODE_INSTALL_SKILLS:-1}" != 0 ] &&
   "$dest/$binary" skill --help >/dev/null 2>&1; then
    "$dest/$binary" skill install || echo "Check agent profiles with prod-code skill status" >&2
fi
