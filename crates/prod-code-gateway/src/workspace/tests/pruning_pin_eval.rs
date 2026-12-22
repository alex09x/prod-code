/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The copy of a checkout pinned to this node carries a marker. No automatic removal takes the
//! marked copy of a main checkout, however long it has been idle, and that of a worktree goes
//! later than an unmarked one.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::workspace::manager::WorkspaceManager;
use crate::workspace::pin_marker::{PIN_MARKER, is_pinned, record_pin, removable};
use crate::workspace::prune::{
    LAST_USED_MARKER, idle_for, prune_stale_main_workspace_dirs, prune_stale_worktree_dirs,
    prune_worktree_dirs_for_space, touch_last_used,
};
use crate::workspace::usage::claim_for_removal;

const HOUR: Duration = Duration::from_secs(3600);
const DAY: Duration = Duration::from_secs(86_400);

/// A copy with a source file whose last use was `days` ago.
fn copy(storage: &Path, name: &str, days: u64) -> PathBuf {
    copy_idle(storage, name, DAY * days as u32)
}

fn copy_idle(storage: &Path, name: &str, idle: Duration) -> PathBuf {
    let dir = storage.join(name);
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("src/lib.rs"), "x").unwrap();
    touch_last_used(&dir);
    std::fs::File::options()
        .write(true)
        .open(dir.join(LAST_USED_MARKER))
        .unwrap()
        .set_modified(SystemTime::now() - idle)
        .unwrap();
    dir
}

#[test]
fn the_marker_is_written_removed_and_never_creates_a_copy() {
    let temp = tempfile::tempdir().unwrap();
    let dir = copy(temp.path(), "repo--00000001", 0);
    assert!(!is_pinned(&dir));
    record_pin(&dir, true);
    assert!(dir.join(PIN_MARKER).is_file() && is_pinned(&dir));
    record_pin(&dir, true);
    assert!(is_pinned(&dir), "marking twice keeps the marker");
    record_pin(&dir, false);
    assert!(!dir.join(PIN_MARKER).exists());
    record_pin(&dir, false);

    let missing = temp.path().join("repo--00000002");
    record_pin(&missing, true);
    assert!(!missing.exists(), "a copy that is not there is not created");
}

#[tokio::test]
async fn a_pinned_main_copy_is_kept_while_an_identical_unmarked_one_is_removed() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let pinned = copy(storage, "alpha--00000001", 365);
    let plain = copy(storage, "beta--00000002", 365);
    record_pin(&pinned, true);

    let removed = prune_stale_main_workspace_dirs(storage, DAY, 7 * DAY, &manager).await;

    let paths: Vec<_> = removed.iter().map(|copy| copy.path.clone()).collect();
    assert_eq!(paths, [plain.clone()]);
    assert!(!plain.exists());
    assert!(pinned.join("src/lib.rs").is_file() && is_pinned(&pinned));

    // Once the connection stops pinning, the next sweep takes it like any idle copy.
    record_pin(&pinned, false);
    let removed = prune_stale_main_workspace_dirs(storage, DAY, 7 * DAY, &manager).await;
    assert_eq!(removed.len(), 1);
    assert!(!pinned.exists());
}

#[tokio::test]
async fn a_pinned_worktree_copy_outlives_an_unpinned_one_by_days() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let pinned = copy(storage, "repo--wt-00000001", 2);
    let deleted = copy(storage, "repo--wt-00000002", 4);
    let plain = copy(storage, "repo--wt-00000003", 2);
    record_pin(&pinned, true);
    record_pin(&deleted, true);

    let mut removed = prune_stale_worktree_dirs(storage, 24 * HOUR, &manager).await;
    removed.sort();
    assert_eq!(removed, [deleted, plain]);
    assert!(pinned.join("src/lib.rs").is_file());

    // A node told to keep unpinned copies longer than that keeps the pinned ones as long.
    let old = copy(storage, "repo--wt-00000004", 5);
    record_pin(&old, true);
    let removed = prune_stale_worktree_dirs(storage, 7 * DAY, &manager).await;
    assert_eq!(removed, [] as [PathBuf; 0]);
    assert!(old.is_dir());
}

#[tokio::test]
async fn pinned_worktree_copies_go_last_when_space_runs_low() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let copies = [
        ("repo--wt-00000001", 2 * HOUR, false),
        ("repo--wt-00000002", 30 * DAY, true),
        ("repo--wt-00000003", 2 * DAY, true),
        ("repo--wt-00000004", 2 * HOUR, true),
        ("repo--wt-00000005", HOUR / 2, true),
    ]
    .map(|(name, idle, pinned)| {
        let dir = copy_idle(storage, name, idle);
        record_pin(&dir, pinned);
        dir
    });

    // Low, whatever is removed: the unpinned copy first, then pinned ones idle for a day.
    let removed = prune_worktree_dirs_for_space(storage, 0.2, &manager, |_| Some(0.1)).await;
    assert_eq!(removed, copies[..3]);

    // So full that the node refuses commands: an hour is enough, and one in use stays.
    let removed = prune_worktree_dirs_for_space(storage, 0.2, &manager, |_| Some(0.03)).await;
    assert_eq!(removed, copies[3..4]);
    assert!(copies[4].join("src/lib.rs").is_file());
}

#[tokio::test]
async fn a_pinned_copy_stays_when_an_unpinned_one_frees_enough() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let pinned = copy(storage, "repo--wt-00000001", 30);
    let plain = copy(storage, "repo--wt-00000002", 2);
    record_pin(&pinned, true);
    let free = |_: &Path| Some(if plain.exists() { 0.03 } else { 0.3 });

    let removed = prune_worktree_dirs_for_space(storage, 0.2, &manager, free).await;

    assert_eq!(removed, [plain.clone()]);
    assert!(pinned.join("src/lib.rs").is_file());
}

/// A marker written after the pruner saw the copy idle and before it claims the copy makes the
/// claim refuse: the check is made again under the lock the marker is written under.
#[test]
fn a_marker_written_between_the_idle_check_and_the_claim_keeps_the_copy() {
    let temp = tempfile::tempdir().unwrap();
    let dir = copy(temp.path(), "alpha--00000001", 365);
    assert!(removable(&dir, DAY, None), "the pruner finds the copy idle");
    assert!(idle_for(&dir, SystemTime::now()) >= DAY);

    record_pin(&dir, true);

    assert!(claim_for_removal(&dir, |p| removable(p, DAY, None)).is_none());
    assert!(dir.join("src/lib.rs").is_file(), "the copy is still there");

    record_pin(&dir, false);
    let tombstone =
        claim_for_removal(&dir, |p| removable(p, DAY, None)).expect("unmarked, it goes");
    assert!(!dir.exists() && tombstone.is_dir());
}
