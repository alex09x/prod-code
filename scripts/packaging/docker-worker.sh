#!/bin/sh
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
# Run on the selected Linux worker as an unprivileged account.
set -eu
[ "$#" = 1 ] || { echo "usage: $0 LOCAL_TOOLCHAIN_IMAGE" >&2; exit 2; }
[ "$(uname -s)" = Linux ] && [ "$(id -u)" != 0 ] || {
    echo "Run as a non-root user on Linux" >&2
    exit 1
}
binary=$(command -v prod-code-server)
case "$binary" in /*) ;; *) echo 'Install the native gateway on PATH' >&2; exit 1 ;; esac
[ -f "$binary" ] && [ -x "$binary" ] || exit 1
case "$1" in -*|'') echo 'Supply a local image name' >&2; exit 2 ;; esac
umask 077
dir=$(mktemp -d /tmp/prod-code-worker.XXXXXXXX)
trap 'rm -rf "$dir"' EXIT
echo "Forward this private socket through SSH: $dir/worker.sock"
docker run --rm --pull=never --network none --read-only \
    --user "$(id -u):$(id -g)" --cap-drop ALL --security-opt no-new-privileges \
    --pids-limit 512 --cpus 4 --memory 4g \
    --tmpfs /tmp:rw,exec,nosuid,nodev,size=2g,mode=1777 \
    --mount "type=bind,src=$dir,dst=/run/prod-code" \
    --mount "type=bind,src=$binary,dst=/usr/local/bin/prod-code-server,readonly" \
    --env HOME=/tmp --env PROD_CODE_PEERS= \
    --entrypoint /usr/local/bin/prod-code-server "$1" \
    --socket-only --socket-path /run/prod-code/worker.sock --storage /tmp/workspaces
