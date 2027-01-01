/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use super::manager::WorkspaceManager;
use super::pin_marker::{is_pinned, log_skipped, removable};
use super::prune_report::{PrunedCopy, dir_size_bytes, log_sweep_summary};
use super::types::unix_now;
use super::usage::{claim_for_removal, in_use_under, remove_leftover_tombstones, remove_tombstone};

/// Whether a session, a remote command or a loaded engine uses the copy at `path` or a project
/// below it: a nested `engine_subpath` engine and a dedicated editor hold keys of their own, not
/// the checkout's (#1524).
pub(super) async fn in_use(manager: &WorkspaceManager, path: &Path) -> bool {
    in_use_under(path) || manager.is_loaded_under(path).await
}

/// Marker file whose mtime records the last handshake on a workspace directory.
pub const LAST_USED_MARKER: &str = ".prod-code-last-used";

/// How long a workspace directory has gone unused: since its last-used marker, or the directory
/// itself when it has none.
pub(crate) fn idle_for(path: &Path, now: SystemTime) -> Duration {
    std::fs::metadata(path.join(LAST_USED_MARKER))
        .or_else(|_| std::fs::metadata(path))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| now.duration_since(t).ok())
        .unwrap_or_default()
}

/// The share of the filesystem holding `path` that is free for use (0.0 to 1.0); `None` when it
/// cannot be read. A path that does not exist yet, such as a new storage directory before the
/// first sync, is measured on its nearest existing ancestor, the filesystem it will be made on
/// (#1429).
pub fn free_share(path: &Path) -> Option<f64> {
    let path = path.ancestors().find(|p| p.exists())?;
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statvfs` only writes the struct it is given, and the path is NUL-terminated.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        let total = stat.f_blocks as f64 * stat.f_frsize as f64;
        (total > 0.0).then(|| stat.f_bavail as f64 * stat.f_frsize as f64 / total)
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// The free and total bytes of the filesystem holding `path`; `None` when it cannot be read (#809, #810).
pub fn free_and_total_bytes(path: &Path) -> Option<(u64, u64)> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: `statvfs` only writes the struct it is given, and the path is NUL-terminated.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statvfs(path.as_ptr(), &mut stat) } != 0 {
            return None;
        }
        let total = stat.f_blocks as u64 * stat.f_frsize as u64;
        let free = stat.f_bavail as u64 * stat.f_frsize as u64;
        Some((free, total))
    }
    #[cfg(not(unix))]
    {
        None
    }
}

/// How long a pinned worktree copy stays without use. Its checkout has no other node to go to,
/// so it outlives a weekend; a deleted one must not stay for ever (#2386).
pub(crate) const PINNED_WORKTREE_MAX_IDLE: Duration = Duration::from_secs(3 * 86_400);

/// Removes `<repo>--wt-*` workspace directories that have not been used for `max_age` and are
/// not loaded, and pinned ones after [`PINNED_WORKTREE_MAX_IDLE`]. A client whose worktree
/// reappears simply resyncs. Returns the removed paths.
pub async fn prune_stale_worktree_dirs(
    storage_root: &Path,
    max_age: Duration,
    manager: &WorkspaceManager,
) -> Vec<PathBuf> {
    let mut removed = Vec::new();
    remove_leftover_tombstones(storage_root);
    let Ok(entries) = std::fs::read_dir(storage_root) else {
        return removed;
    };
    let now = SystemTime::now();
    let pinned_max_age = Some(max_age.max(PINNED_WORKTREE_MAX_IDLE));
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if !path.is_dir() || name.starts_with('.') || !name.contains("--wt-") {
            continue;
        }
        if in_use(manager, &path).await {
            continue;
        }
        let idle = idle_for(&path, now);
        if idle < max_age {
            continue;
        }
        let Some(tombstone) = claim_for_removal(&path, |p| removable(p, max_age, pinned_max_age))
        else {
            if is_pinned(&path) {
                log_skipped(&path);
            }
            continue;
        };
        match remove_tombstone(&tombstone) {
            Ok(()) => {
                crate::sync::config_meta::remove_workspace(&path);
                tracing::info!(
                    workspace = %path.display(),
                    idle_hours = idle.as_secs() / 3600,
                    idle_secs = idle.as_secs(),
                    "🧹 pruned stale worktree workspace"
                );
                removed.push(path);
            }
            Err(e) => {
                tracing::warn!(error = %e, workspace = %path.display(), "failed to prune worktree workspace")
            }
        }
    }
    removed
}

/// Removes main (non-worktree) workspace directories that have not been used for `max_age`,
/// are not loaded, and have no active or loaded worktree copies. Returns each removed copy with
/// the apparent size of the files whose last link it removed.
pub async fn prune_stale_main_workspace_dirs(
    storage_root: &Path,
    max_age: Duration,
    worktree_max_age: Duration,
    manager: &WorkspaceManager,
) -> Vec<PrunedCopy> {
    let mut removed = Vec::new();
    let Ok(entries) = std::fs::read_dir(storage_root) else {
        return removed;
    };
    let now = SystemTime::now();
    let all_paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    crate::sync::config_meta::prune_orphans(storage_root);

    for path in &all_paths {
        if !path.is_dir() {
            continue;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        // Skip hidden directories (e.g. .prod-code-shadow, .git)
        if name.starts_with('.') || name == "lost+found" {
            continue;
        }
        // Worktrees are handled separately by prune_stale_worktree_dirs
        if name.contains("--wt-") {
            continue;
        }
        // Main workspace must not be loaded or used, nor any project below it.
        if in_use(manager, path).await {
            continue;
        }
        if is_pinned(path) {
            log_skipped(path);
            continue;
        }
        let idle = idle_for(path, now);
        if idle < max_age {
            continue;
        }

        // Base repository protection:
        // Check if any worktree of this base repo is currently loaded or still active on disk.
        // Worktree copies are matched by the base the client recorded for them, not by name:
        // `<folder>--wt-*` is shared by every repository with that folder name.
        let mut has_active_worktree = false;
        for other in &all_paths {
            if other != path && other.is_dir() && super::base_link::is_worktree_of(other, path) {
                // If the worktree is loaded in memory, the base repo must not be pruned
                if manager.is_loaded(other).await {
                    has_active_worktree = true;
                    break;
                }
                // If worktree pruning is disabled (worktree_max_age == 0) or worktree was used within worktree_max_age,
                // the worktree is still active on disk, so protect the base repo.
                if worktree_max_age.is_zero() || idle_for(other, now) < worktree_max_age {
                    has_active_worktree = true;
                    break;
                }
            }
        }

        if has_active_worktree {
            tracing::debug!(
                workspace = %path.display(),
                "main workspace is idle but protected by active worktrees"
            );
            continue;
        }

        let Some(tombstone) = claim_for_removal(path, |p| removable(p, max_age, None)) else {
            continue;
        };
        // The copy is already moved aside and nobody can enter it: measure it before it goes.
        let bytes = dir_size_bytes(&tombstone);
        match remove_tombstone(&tombstone) {
            Ok(()) => {
                crate::sync::config_meta::remove_workspace(path);
                tracing::info!(
                    workspace = %path.display(),
                    idle_hours = idle.as_secs() / 3600,
                    idle_secs = idle.as_secs(),
                    apparent_bytes_removed = bytes,
                    "🧹 pruned stale main workspace"
                );
                removed.push(PrunedCopy {
                    path: path.clone(),
                    bytes,
                });
            }
            Err(e) => {
                tracing::warn!(error = %e, workspace = %path.display(), "failed to prune main workspace")
            }
        }
    }
    log_sweep_summary(&removed);
    removed
}

/// Records a handshake on the workspace directory for [`prune_stale_worktree_dirs`].
pub fn touch_last_used(workspace_dir: &Path) {
    let marker = workspace_dir.join(LAST_USED_MARKER);
    let _ = std::fs::write(&marker, unix_now().to_string());
}

/// Persists a specific timestamp as the last-used time on the workspace directory.
pub fn touch_last_used_at(workspace_dir: &Path, ts: u64) {
    let marker = workspace_dir.join(LAST_USED_MARKER);
    let _ = std::fs::write(&marker, ts.to_string());
    if let Ok(file) = std::fs::File::options().write(true).open(&marker) {
        let system_time = SystemTime::UNIX_EPOCH + Duration::from_secs(ts);
        let _ = file.set_modified(system_time);
    }
}
