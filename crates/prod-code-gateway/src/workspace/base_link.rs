/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The origin copy a worktree copy belongs to, as the client named it.
//!
//! A worktree copy is named `<origin folder>--wt-<hash>`, while its origin checkout's copy is
//! `<origin folder>--<hash of its path>`: the base cannot be read back from the name, and two
//! repositories with the same folder name share the `--wt-` prefix. The client sends the base
//! (`seed_from`) with every manifest probe, and the gateway keeps it beside the copy, in the
//! storage root's sync metadata directory, so pruning and engine sharing find the right base.

use crate::sync::config_meta::METADATA_DIR;
use std::path::{Path, PathBuf};

const BASE_FILE: &str = "worktree-base";

fn link_path(workspace_root: &Path) -> Option<PathBuf> {
    Some(
        workspace_root
            .parent()?
            .join(METADATA_DIR)
            .join(workspace_root.file_name()?)
            .join(BASE_FILE),
    )
}

/// Records that the copy at `workspace_root` is a worktree of the copy named `base_name`.
pub(crate) fn record(workspace_root: &Path, base_name: &str) {
    if base_name.trim().is_empty() {
        return;
    }
    let base = super::sanitize_identifier(base_name.trim());
    let Some(path) = link_path(workspace_root) else {
        return;
    };
    // A copy is never its own base.
    if workspace_root.file_name() == Some(std::ffi::OsStr::new(&base)) {
        return;
    }
    if std::fs::read_to_string(&path).is_ok_and(|current| current == base) {
        return;
    }
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, &base));
    if let Err(error) = written {
        tracing::warn!(%error, workspace = %workspace_root.display(), "failed to record worktree base");
    }
}

/// The name of the copy the worktree copy at `workspace_root` belongs to, if recorded.
pub(crate) fn recorded(workspace_root: &Path) -> Option<String> {
    let base = std::fs::read_to_string(link_path(workspace_root)?).ok()?;
    let base = base.trim();
    (!base.is_empty()).then(|| base.to_string())
}

/// Whether the copy `worktree` is a worktree of the copy `base` (both under one storage root).
/// A recorded base decides; a copy without one (made before bases were recorded) falls back to
/// the `<base>--wt-` name prefix of the older naming, where the base was the bare folder name.
pub(crate) fn is_worktree_of(worktree: &Path, base: &Path) -> bool {
    let (Some(wt_name), Some(base_name)) = (
        worktree.file_name().and_then(|n| n.to_str()),
        base.file_name().and_then(|n| n.to_str()),
    ) else {
        return false;
    };
    match recorded(worktree) {
        Some(recorded) => recorded == base_name,
        None => wt_name.starts_with(&format!("{base_name}--wt-")),
    }
}
