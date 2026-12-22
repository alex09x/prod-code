#!/usr/bin/env bash
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
# Install the Rust Intelligence release that the CI tests use. Only CI pins a version:
# a gateway starts the ridx installed on its node, which is updated without a prod-code release.
set -euo pipefail
: "${RUNNER_TEMP:?}"
version=0.5.1
checksum=e57f9488552a1a88b7986f6935daffce590592e73387b78ee821f08b66aca601
bin="$RUNNER_TEMP/test-language-tools/bin"
mkdir -p "$bin"
if test -x "$bin/ridx-driver" && test -x "$bin/ridx" &&
    "$bin/ridx" --version | grep -Fq "ridx $version "; then
    exit 0
fi
name=ridx-x86_64-unknown-linux-gnu
archive="$RUNNER_TEMP/$name-$version.tar.gz"
curl -fsSL --retry 3 --retry-all-errors --max-time 300 \
    "https://github.com/alex09x/rust-intelligence/releases/download/v$version/$name.tar.gz" \
    -o "$archive"
printf '%s  %s\n' "$checksum" "$archive" | sha256sum -c -
for program in ridx ridx-driver; do
    tar -xzf "$archive" -O "$name/$program" > "$bin/$program"
    chmod 755 "$bin/$program"
done
rm -f "$archive"
"$bin/ridx" --version | grep -F "ridx $version "
