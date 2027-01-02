/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The idle main-copy cleanup removes copies older than its threshold with their `target/`,
//! keeps the ones in use or loaded, and reports the apparent bytes removed. Ages are
//! faked with `touch_last_used_at`; nothing sleeps.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::fixtures::loaded;
use crate::workspace::manager::WorkspaceManager;
use crate::workspace::prune::{prune_stale_main_workspace_dirs, touch_last_used_at};
use crate::workspace::prune_report::{PrunedCopy, total_bytes};
use crate::workspace::types::unix_now;
use crate::workspace::usage::WorkspaceUse;

const HOUR: u64 = 3600;

/// A copy with a source file of `src` bytes and a `target/` file of `target` bytes, last used
/// `hours` ago.
fn copy(storage: &Path, name: &str, hours: u64, src: usize, target: usize) -> PathBuf {
    let dir = storage.join(name);
    std::fs::create_dir_all(dir.join("target/debug")).unwrap();
    std::fs::write(dir.join("main.rs"), vec![b'a'; src]).unwrap();
    std::fs::write(dir.join("target/debug/app"), vec![b'b'; target]).unwrap();
    touch_last_used_at(&dir, unix_now() - hours * HOUR);
    dir
}

async fn sweep(storage: &Path, hours: u64, manager: &WorkspaceManager) -> Vec<PrunedCopy> {
    prune_stale_main_workspace_dirs(
        storage,
        Duration::from_secs(hours * HOUR),
        Duration::from_secs(HOUR),
        manager,
    )
    .await
}

/// With a threshold of 6 hours, a copy last used 7 hours ago goes with its `target/`; one used
/// 5 hours ago stays.
#[tokio::test]
async fn a_copy_idle_past_the_threshold_goes_with_its_target_and_a_younger_one_stays() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let old = copy(storage, "app--11111111", 7, 10, 100);
    let young = copy(storage, "app--22222222", 5, 10, 100);

    let removed = sweep(storage, 6, &manager).await;

    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].path, old);
    assert!(!old.exists() && !old.join("target").exists());
    assert!(young.join("target/debug/app").is_file());
}

/// A copy a session or command holds, and a copy the manager has loaded, stay however old.
#[tokio::test]
async fn a_copy_in_use_or_loaded_stays_however_old_it_is() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let held = copy(storage, "app--33333333", 1000, 10, 100);
    let engine = copy(storage, "app--44444444", 1000, 10, 100);
    let idle = copy(storage, "app--55555555", 1000, 10, 100);
    let guard = WorkspaceUse::enter(&held);
    manager
        .insert_ready_for_test(loaded(engine.to_str().unwrap(), 0))
        .await;

    let removed = sweep(storage, 6, &manager).await;

    assert_eq!(removed.len(), 1);
    assert_eq!(removed[0].path, idle);
    assert!(held.join("target/debug/app").is_file());
    assert!(engine.join("target/debug/app").is_file());
    drop(guard);
}

/// Each removed copy reports the bytes of the files written into it, and the sweep total is
/// their sum; a kept copy adds nothing.
#[tokio::test]
async fn each_removed_copy_reports_its_bytes_and_the_sweep_total_is_their_sum() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let a = copy(storage, "app--66666666", 48, 1_000, 4_000);
    let b = copy(storage, "app--77777777", 30, 20, 300);
    let kept = copy(storage, "app--88888888", 1, 99_999, 99_999);

    let mut removed = sweep(storage, 24, &manager).await;
    removed.sort_by(|x, y| x.path.cmp(&y.path));

    assert_eq!(
        removed,
        vec![
            PrunedCopy {
                path: a,
                bytes: 5_000 + marker_len(48),
            },
            PrunedCopy {
                path: b,
                bytes: 320 + marker_len(30),
            },
        ]
    );
    assert_eq!(
        total_bytes(&removed),
        5_320 + marker_len(48) + marker_len(30)
    );
    assert!(kept.exists());
}

#[cfg(unix)]
#[tokio::test]
async fn a_sweep_counts_only_the_last_link_across_removed_copies() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let a = copy(root, "app--11111111", 48, 100, 4000);
    let b = copy(root, "app--22222222", 48, 200, 8000);
    let kept = copy(root, "app--33333333", 1, 300, 9000);
    std::fs::hard_link(a.join("target/debug/app"), b.join("shared")).unwrap();
    std::fs::hard_link(b.join("target/debug/app"), kept.join("shared")).unwrap();
    let removed = sweep(root, 24, &WorkspaceManager::new()).await;
    assert_eq!(removed.len(), 2);
    assert_eq!(total_bytes(&removed), 4300 + 2 * marker_len(48));
    assert_eq!(std::fs::metadata(kept.join("shared")).unwrap().len(), 8000);
}

/// The last-used marker holds the timestamp as decimal text, and counts as part of the copy.
fn marker_len(hours: u64) -> u64 {
    (unix_now() - hours * HOUR).to_string().len() as u64
}
