/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The pin marker: a file inside a node copy that says its checkout is pinned to this node
//! (`[cluster] pin`). A client that confirmed the pin on its connection (`NodePinRequest`) has
//! every copy its requests name marked; a connection without a pin removes the marker. The marked
//! copy of a main checkout, only ever served from this node, is not deleted for being idle alone.
//! When the disk is low it goes after the unmarked ones (`space`). A marked worktree copy goes
//! after a longer idle time than an unmarked one: a deleted worktree never connects again to take
//! its marker away (#2386). An explicit drop is not affected by the marker.

use std::path::Path;
use std::time::Duration;

use super::prune::idle_for;
use super::usage::while_claims_wait;

/// The name of the marker file inside a copy.
pub const PIN_MARKER: &str = ".prod-code-pinned";

/// Whether the copy at `workspace_dir` carries the pin marker.
pub fn is_pinned(workspace_dir: &Path) -> bool {
    workspace_dir.join(PIN_MARKER).exists()
}

/// Brings the copy's marker in line with the connection: written when `pinned`, removed when
/// not. A copy that does not exist is left alone, so this never creates a directory. The change
/// is made while no removal is being claimed, so a marker written after a pruner chose the copy
/// makes its claim refuse.
pub fn record_pin(workspace_dir: &Path, pinned: bool) {
    if !workspace_dir.is_dir() {
        return;
    }
    let marker = workspace_dir.join(PIN_MARKER);
    while_claims_wait(|| {
        if pinned {
            if !marker.exists() {
                let _ = std::fs::write(&marker, b"");
            }
        } else {
            let _ = std::fs::remove_file(&marker);
        }
    });
}

/// The check an automatic removal makes, again under the claim lock: the copy has been idle for
/// `max_age`, or for `pinned_max_age` when it carries the pin marker; `None` keeps a marked copy.
pub(crate) fn removable(
    workspace_dir: &Path,
    max_age: Duration,
    pinned_max_age: Option<Duration>,
) -> bool {
    let limit = if is_pinned(workspace_dir) {
        pinned_max_age
    } else {
        Some(max_age)
    };
    let idle = idle_for(workspace_dir, std::time::SystemTime::now());
    limit.is_some_and(|limit| idle >= limit)
}

/// Logs that an automatic removal passed over a pinned copy.
pub(crate) fn log_skipped(workspace_dir: &Path) {
    tracing::debug!(
        workspace = %workspace_dir.display(),
        "kept a copy of a checkout pinned to this node"
    );
}
