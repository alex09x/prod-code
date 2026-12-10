/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The client-side wording for a Rust request that no usable node can serve: the selected node
//! lists Rust but cannot launch its Rust server, or no live node lists Rust at all. The error
//! names the unavailable capability and the ways to a working node, instead of a bare launch
//! failure. No protocol field is involved: the text is matched on the error that arrives.

/// Marks a message already explained, so it is not explained twice.
const MARKER: &str = "the rust capability is unavailable";

/// What the error says on top of the failure: the capability, the missing server and the way out.
const NOTE: &str = "the Rust capability is unavailable on the selected node (its Rust server \
    `ridx` is missing or cannot be launched, or no live node lists Rust). To get a working node, \
    pin a node whose engines include Rust, install ridx on the selected node, or start its \
    gateway with `--rust-server rust-analyzer`";

/// Whether `message` reports that the Rust server could not be launched or that no node serves
/// Rust. Transport and authentication failures are not.
pub fn is_rust_unavailable(message: &str) -> bool {
    let lower = message.to_lowercase();
    if lower.contains(MARKER)
        || ["tls", "certificate", "authentication", "pin confirmation"]
            .iter()
            .any(|word| lower.contains(word))
    {
        return false;
    }
    lower.contains("rust intelligence server did not start")
        || lower.contains("`ridx` is unavailable")
        || lower.contains("no reachable gateway serves rust")
        || (lower.contains("ridx")
            && (lower.contains("no such file or directory") || lower.contains("os error 2")))
}

/// `message` with the explanation put in front when it is a Rust-unavailable failure.
pub fn explain_text(message: &str) -> String {
    if is_rust_unavailable(message) {
        format!("{NOTE}: {message}")
    } else {
        message.to_string()
    }
}

/// `error` with the explanation as its outer context when it is a Rust-unavailable failure.
pub fn explain(error: anyhow::Error) -> anyhow::Error {
    if is_rust_unavailable(&format!("{error:#}")) {
        error.context(NOTE)
    } else {
        error
    }
}
