#!/usr/bin/env bash
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
# Build the Rust Intelligence 0.4.2 server and driver for the CI tests. Only CI pins a version:
# a gateway starts the ridx installed on its node, which is updated without a prod-code release.
set -euo pipefail
: "${RUNNER_TEMP:?}"
revision=d6463b9d9988b24253a320344c1372e634cfd7bc
checksum=8501efe8cc149200fa65310417babb04435b75f8a8e95ad7dbf180009831d6b7
bin="$RUNNER_TEMP/test-language-tools/bin"
mkdir -p "$bin"
if test -x "$bin/ridx-driver" && test -x "$bin/ridx" &&
    "$bin/ridx" --version | grep -Fq "$revision"; then
    exit 0
fi
archive="$RUNNER_TEMP/ridx-$revision.tgz"
if ! test -f "$archive"; then
    curl -fsSL --retry 3 --max-time 300 \
        "https://codeload.github.com/alex09x/rust-intelligence/tar.gz/$revision" \
        -o "$archive.part"
    mv "$archive.part" "$archive"
fi
printf '%s  %s\n' "$checksum" "$archive" | sha256sum -c -
source_dir=$(mktemp -d "$RUNNER_TEMP/ridx-src.XXXXXXXX")
trap 'rm -rf "$source_dir"' EXIT
tar -xzf "$archive" --strip-components=1 -C "$source_dir"
cd "$source_dir"
export RUSTUP_TOOLCHAIN=1.100.0 RIDX_BUILD_COMMIT="$revision" RIDX_BUILD_DIRTY=false
export RUSTC_BOOTSTRAP=1
mitts build --release --locked -p ridx -p ridx-driver --target-dir "$source_dir/target"
target/release/ridx --version | grep -F "$revision"
LD_LIBRARY_PATH="$(rustc --print sysroot)/lib" target/release/ridx-driver --version
install -m755 target/release/ridx target/release/ridx-driver "$bin/"
