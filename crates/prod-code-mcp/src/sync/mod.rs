/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub mod cache;
pub mod engine;
pub mod entry;
pub mod filter_path;
pub mod git;
pub(crate) mod git_symlink;
pub mod include;
mod nested_worktree;
pub mod participation;
pub mod plan;
pub mod pull;
pub(crate) mod pull_write;
pub mod push;
pub(crate) mod read;
pub(crate) mod receipt;
pub mod relevance;
pub mod scan;
pub mod types;
mod upload;

#[cfg(test)]
mod tests;

pub use cache::{
    clear_sync_cache, clear_sync_cache_for, forget_synced_files, load_sync_cache,
    load_sync_cache_for, related_copy_names, resend_lost_files, save_sync_cache,
    save_sync_cache_for, workspace_identity,
};
pub(crate) use engine::EngineProjects;
pub use engine::{
    engine_for_file, engine_project, expected_engine, is_in_dependency_dir, macos_only_cgo,
    manifest_engine_at, other_checkout,
};
pub use filter_path::{
    is_filesystem_root, is_fixture_path, is_synced_git_path, is_synced_git_path_with,
};
pub use include::SyncInclude;
pub use nested_worktree::nested_worktree;
pub use participation::{
    UploadExclusion, UploadExclusionReason, classify_upload_exclusions, stale_mirror_warning,
    sync_omission_warning, upload_exclusion_warning,
};
pub use plan::{commit_workspace_sync, prepare_workspace_sync, prepare_workspace_sync_for};
pub mod artifact;
pub mod artifact_list;
mod artifact_transfer;
pub use artifact::{PullOutcome, pull_remote_files_from};
pub use artifact_list::{ArtifactListOutcome, list_remote_artifacts_from};
pub use pull::{
    LocalMode, apply_pulled_files, apply_pulled_files_for, apply_pulled_files_with,
    pull_remote_files,
};
pub use push::{confirm_node_mirror, gateway_node, push_session_sync, push_workspace_sync};
pub use relevance::is_relevant_code_or_manifest_file;
pub use scan::{collect_dirty_files, collect_dirty_files_incremental, scan_workspace_files};
pub use types::{
    MAX_FILE_SIZE, MAX_JSON_CONFIG_SIZE, MAX_LIBRARY_SIZE, MAX_NON_GIT_WORKSPACE_BYTES,
    MAX_NON_GIT_WORKSPACE_FILES, RELEVANCE_VERSION, SYNC_BATCH_BYTES, SyncCache, SyncFileEntry,
    SyncOutcome, SyncPlan, WorkspaceIdentity,
};
