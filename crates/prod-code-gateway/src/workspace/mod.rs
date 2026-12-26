/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Workspace management: multi-tenant shared workspaces, leader-follower coalescing, and worktree views.

pub(crate) mod base_link;
pub(crate) mod copy_sizes;
pub(crate) mod exec_created;
pub(crate) mod loader;
pub(crate) mod manager;
pub(crate) mod paths;
pub(crate) mod pin_marker;
pub(crate) mod probes;
pub(crate) mod prune;
pub(crate) mod prune_report;
mod ridx_session;
mod server_files;
pub(crate) mod session;
pub(crate) mod shared;
pub(crate) mod space;
pub(crate) mod stale;
pub(crate) mod types;
pub(crate) mod usage;
pub(crate) mod validation;

#[cfg(test)]
mod tests;

pub use copy_sizes::CopySizes;
pub use exec_created::{
    EXEC_CREATED_MARKER, exec_created_paths, present_paths, record_exec_created,
};
pub use manager::{RECLAIM_MIN_IDLE, WorkspaceManager};
pub use paths::{
    extract_workspace_identifier, resolve_server_workspace, sanitize_identifier,
    server_workspace_path, split_worktree_base, worktree_suffix,
};
pub use pin_marker::{PIN_MARKER, is_pinned, record_pin};
pub use prune::{
    LAST_USED_MARKER, free_and_total_bytes, free_share, prune_stale_main_workspace_dirs,
    prune_stale_worktree_dirs, touch_last_used, touch_last_used_at,
};
pub use prune_report::PrunedCopy;
pub(crate) use server_files::ServerFiles;
pub use session::{
    DirectEditLeaseHandle, SessionView, WorkspaceLease, WorktreeEntry, WorktreeOwner,
};
pub use shared::{SharedWorkspace, watched_events};
pub use space::{SpaceSweep, prune_for_space};
pub use stale::{
    ActiveExecGuard, STALE_MARKER, active_exec_snapshot, clear_stale_paths, forget_stale_paths,
    record_stale_paths, record_synced, register_active_exec, stale_paths, synced_since,
};
pub use types::{WatchedChange, WorkspaceKey, default_max_concurrent_engine_loads, unix_now};
pub use usage::WorkspaceUse;
