/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The node's side of `drop`: a client hands back one copy by its exact key.
//!
//! The key is the copy's directory name in the storage root. The handler looks the copy up
//! without creating anything (it never goes through `resolve_server_workspace`), refuses a key
//! that is not a single plain name or has a malformed worktree suffix, waits for a session or a
//! running command to end when asked to, and takes the copy away only through
//! [`claim_for_removal`], so a command that enters it meanwhile is never broken. Worktree copies
//! recorded against the base are left alone.

use crate::workspace::usage::{claim_for_removal, in_use_under, remove_tombstone};
use crate::*;
use prod_code_protocol::{DropOutcome, DropWorkspaceRequest, DropWorkspaceResponse};
use std::path::Component;

#[cfg(test)]
mod tests;

/// How often a busy copy is looked at again while the client waits for it.
const POLL: Duration = Duration::from_millis(100);

fn answer(outcome: DropOutcome, bytes_freed: u64, reason: Option<String>) -> DropWorkspaceResponse {
    DropWorkspaceResponse {
        outcome,
        bytes_freed,
        reason,
    }
}

/// A single plain name. Worktrees require the full, generated hash.
pub(crate) fn refusal(key: &str) -> Option<&'static str> {
    if key.is_empty() {
        Some("the key is empty")
    } else if key.contains('/') || key.contains('\\') || key.contains('\0') {
        Some("the key is not a single path component")
    } else if key.contains("..") {
        Some("the key contains `..`")
    } else if key.starts_with('.') {
        Some("the key starts with a dot")
    } else if let Some((folder, hash)) = key.rsplit_once("--wt-")
        && (folder.is_empty()
            || hash.len() != 8
            || !hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
    {
        Some("expected <repo>--wt-<8 lowercase hex digits>")
    } else if !matches!(
        Path::new(key).components().collect::<Vec<_>>().as_slice(),
        [Component::Normal(_)]
    ) {
        Some("the key is not a single path component")
    } else {
        None
    }
}

/// A real directory, not a link to one.
fn is_copy_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.is_dir())
}

/// The bytes of the files below `root`, links not followed.
fn dir_bytes(root: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => pending.push(entry.path()),
                Ok(kind) if kind.is_file() => {
                    total += entry.metadata().map_or(0, |meta| meta.len());
                }
                _ => {}
            }
        }
    }
    total
}

/// Answers one drop request. Nothing is created: a key with no copy is `not_found` and leaves
/// the storage as it was.
pub(crate) async fn drop_copy(
    req: &DropWorkspaceRequest,
    state: &ServerState,
) -> DropWorkspaceResponse {
    if let Some(why) = refusal(&req.key) {
        return answer(DropOutcome::Refused, 0, Some(why.to_string()));
    }
    // Sessions key their use on the canonical storage root.
    let storage =
        std::fs::canonicalize(&state.storage_root).unwrap_or_else(|_| state.storage_root.clone());
    let path = storage.join(&req.key);
    if !is_copy_dir(&path) {
        return answer(DropOutcome::NotFound, 0, None);
    }

    let deadline = Instant::now() + Duration::from_secs(req.wait_secs);
    let tombstone = loop {
        if !in_use_under(&path) {
            // Only an idle engine holds the copy now: let it go, then take the copy in one step.
            state.workspace_manager.unload_under(&path).await;
            if let Some(tombstone) = claim_for_removal(&path, |_| true) {
                break tombstone;
            }
            if !is_copy_dir(&path) {
                return answer(DropOutcome::NotFound, 0, None);
            }
        }
        let now = Instant::now();
        if now >= deadline {
            let reason = "a session or a running command uses the copy".to_string();
            return answer(DropOutcome::Busy, 0, Some(reason));
        }
        tokio::time::sleep(POLL.min(deadline - now)).await;
    };

    let removal = {
        let tombstone = tombstone.clone();
        tokio::task::spawn_blocking(move || {
            let bytes = dir_bytes(&tombstone);
            remove_tombstone(&tombstone).map(|()| bytes)
        })
        .await
    };
    // The copy is gone from its name whatever became of the deletion: what is kept for it goes.
    crate::sync::config_meta::remove_workspace(&path);
    state.search_indexes.forget(&path);
    if let Some(recent) = state.workspace_manager.recent.get() {
        recent.forget(&path);
    }
    let node = state.advertise.read().await.clone();
    match removal {
        Ok(Ok(bytes)) => {
            tracing::info!(key = %req.key, bytes_freed = bytes, %node, "🧹 dropped a workspace copy on request");
            answer(DropOutcome::Removed, bytes, None)
        }
        Ok(Err(error)) => {
            tracing::warn!(key = %req.key, %error, %node, "a dropped workspace copy was not fully deleted");
            let reason = format!("the copy was moved aside but not fully deleted: {error}");
            answer(DropOutcome::Failed, 0, Some(reason))
        }
        Err(error) => {
            tracing::warn!(key = %req.key, %error, %node, "the deletion of a dropped workspace copy failed");
            answer(DropOutcome::Failed, 0, Some(error.to_string()))
        }
    }
}
