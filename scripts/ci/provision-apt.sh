#!/usr/bin/env bash
# prod-code — Remote code intelligence
# Copyright (c) 2026 Alexander Panasenko
# Contact: alex@prod.codes
# Author: https://prod.codes/about/
# Project: https://github.com/alex09x/prod-code
# SPDX-License-Identifier: MIT OR Apache-2.0
#
# Installs the given apt packages on a CI runner. The third-party Microsoft apt repository on the
# hosted image can answer 403 and make `apt-get update` exit 100; none of our packages come from
# it, so its sources are disabled first. A remaining update failure (an unrelated source) is
# only a warning; a failed install fails the step.
set -euo pipefail

if (($# == 0)); then
    echo "usage: provision-apt.sh PACKAGE..." >&2
    exit 2
fi

apt_get="${APT_GET-apt-get}"
apt_sudo="${APT_SUDO-sudo}"
sources_list="${APT_SOURCES_LIST-/etc/apt/sources.list}"
sources_dir="${APT_SOURCES_LIST_D-/etc/apt/sources.list.d}"
ms_host='packages\.microsoft\.com'
active_ms="^[[:space:]]*[^#[:space:]].*$ms_host"

# Every network step is bounded and says what it is doing.
apt_options=(-o Acquire::Retries=3 -o Acquire::http::Timeout=30 -o Acquire::https::Timeout=30
    -o DPkg::Lock::Timeout=120)

# $apt_sudo is deliberately unquoted: it may be empty or a command with arguments.
# shellcheck disable=SC2086
run() { $apt_sudo timeout 600 "$@"; }

# shellcheck disable=SC2086
comment_out() {
    $apt_sudo sed -i.bak -E "/^[[:space:]]*#/! s|^(.*$ms_host.*)\$|# \\1|" "$1"
    $apt_sudo rm -f "$1.bak"
}

disable_microsoft_sources() {
    local file
    if test -f "$sources_list" && grep -Eq "$active_ms" "$sources_list"; then
        echo "disabling packages.microsoft.com entries in $sources_list"
        comment_out "$sources_list"
    fi
    test -d "$sources_dir" || return 0
    for file in "$sources_dir"/*.list "$sources_dir"/*.sources; do
        test -f "$file" || continue
        grep -Eq "$active_ms" "$file" || continue
        echo "disabling packages.microsoft.com source $file"
        case "$file" in
            *.list) comment_out "$file" ;;
            # shellcheck disable=SC2086
            *) $apt_sudo mv "$file" "$file.disabled" ;;
        esac
    done
}

echo "installing $* with apt"
disable_microsoft_sources
if ! run "$apt_get" "${apt_options[@]}" update; then
    echo "warning: apt-get update failed; continuing with the install" >&2
fi
run "$apt_get" "${apt_options[@]}" install -y --no-install-recommends "$@"
