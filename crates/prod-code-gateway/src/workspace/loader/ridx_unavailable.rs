/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The load error for a Rust workspace whose configured server, `ridx`, cannot be launched.

use std::path::Path;

/// The error for a node that is set to serve Rust with `ridx` but has none: names the missing
/// server and the three ways out. Free of host names, addresses and paths on purpose, since it
/// is sent to clients.
pub(crate) fn ridx_unavailable_error() -> anyhow::Error {
    anyhow::anyhow!(
        "the Rust server `ridx` is unavailable on this node: no ridx executable was found. \
         Install ridx on this node, start the gateway with `--rust-server rust-analyzer`, \
         or select a node that lists Rust in its engines"
    )
}

/// Fails with [`ridx_unavailable_error`] when `ridx` resolved nowhere (`None`).
pub(crate) fn require_ridx(ridx: Option<&Path>) -> anyhow::Result<()> {
    match ridx {
        Some(_) => Ok(()),
        None => Err(ridx_unavailable_error()),
    }
}
