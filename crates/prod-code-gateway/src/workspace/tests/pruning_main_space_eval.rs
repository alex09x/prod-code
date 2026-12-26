/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! With a low disk, idle copies of main checkouts go too, pinned ones included (#2419), and what
//! stays is named with its reason (#2418). Ages are faked on the last-used marker.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use futures_util::FutureExt as _;

use super::fixtures::loaded;
use crate::workspace::base_link;
use crate::workspace::exec_created::{EXEC_CREATED_MARKER, present_paths, record_exec_created};
use crate::workspace::manager::WorkspaceManager;
use crate::workspace::pin_marker::record_pin;
use crate::workspace::prune::touch_last_used_at;
use crate::workspace::space::{SpaceSweep, Why};
use crate::workspace::types::unix_now;
use crate::workspace::usage::WorkspaceUse;
use crate::workspace::{CopySizes, prune_for_space};

/// Low, and nothing that is removed changes it. A node this short still runs commands.
const LOW: f64 = 0.10;
/// The node refuses commands.
const FULL: f64 = 0.03;
const WANTED: f64 = 0.15;

fn age(dir: &Path, hours: u64) {
    touch_last_used_at(dir, unix_now() - hours * 3600);
}

fn copy(storage: &Path, name: &str, hours: u64, pinned: bool) -> PathBuf {
    let dir = storage.join(name);
    std::fs::create_dir_all(dir.join("target")).unwrap();
    std::fs::write(dir.join("lib.rs"), "x").unwrap();
    std::fs::write(dir.join("target/app"), vec![0; 1000]).unwrap();
    record_pin(&dir, pinned);
    age(&dir, hours);
    dir
}

async fn sweep(storage: &Path, manager: &WorkspaceManager, free: f64) -> SpaceSweep {
    prune_for_space(storage, WANTED, true, manager, |_| Some(free)).await
}

fn why(sweep: &SpaceSweep, path: &Path) -> Option<Why> {
    let kept = sweep.kept.iter().find(|copy| copy.path == path);
    kept.map(|copy| copy.why)
}

#[tokio::test]
async fn main_copies_go_after_worktrees_the_longest_unused_first_and_pinned_ones_last() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let pinned = copy(storage, "app--00000001", 90, true);
    let older_pinned = copy(storage, "app--00000002", 200, true);
    let plain = copy(storage, "app--00000003", 30, false);
    let worktree = copy(storage, "lib--wt-00000004", 2, false);
    let pinned_worktree = copy(storage, "lib--wt-00000005", 25, true);

    let swept = sweep(storage, &manager, LOW).await;

    let order = [worktree, pinned_worktree, plain, older_pinned, pinned];
    assert_eq!(swept.removed, order);
    assert!(order.iter().all(|path| !path.exists()));
    assert_eq!((swept.kept.len(), swept.still_low), (0, Some(LOW)));
}

#[tokio::test]
async fn the_sweep_ends_when_enough_space_is_free() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let oldest = copy(storage, "app--00000001", 300, true);
    let older = copy(storage, "app--00000002", 200, true);
    let newer = copy(storage, "app--00000003", 100, true);
    // Two of the three have to go.
    let free = |_: &Path| {
        let copies = [&oldest, &older, &newer];
        let gone = copies.iter().filter(|copy| !copy.exists()).count();
        Some(0.05 + 0.05 * gone as f64)
    };

    let swept = prune_for_space(storage, WANTED, true, &manager, free).await;

    assert_eq!(swept.removed, [oldest.clone(), older.clone()]);
    assert!(newer.join("target/app").is_file());
    assert_eq!(swept.still_low, None);

    // With room, a pinned copy stays however old it is.
    age(&newer, 5000);
    let swept = prune_for_space(storage, WANTED, true, &manager, |_| Some(0.5)).await;
    assert!(swept.removed.is_empty() && newer.exists());
}

#[tokio::test]
async fn every_protected_copy_stays_and_says_why() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let old = |name: &str| copy(storage, name, 500, true);
    let (held, nested, engine) = (
        old("held--00000001"),
        old("nested--00000002"),
        old("engine--00000003"),
    );
    let (base, made, foreign) = (
        old("base--00000004"),
        old("made--00000005"),
        old("models--00000006"),
    );
    let recent = copy(storage, "recent--00000007", 23, true);
    let gone = old("gone--00000008");
    let uses = (
        WorkspaceUse::enter(&held),
        WorkspaceUse::enter(&nested.join("sub")),
    );
    age(&held, 500);
    manager
        .insert_ready_for_test(loaded(engine.join("sub").to_str().unwrap(), 0))
        .await;
    let worktree = copy(storage, "base--wt-00000009", 0, true);
    base_link::record(&worktree, "base--00000004");
    let before = present_paths(&made);
    std::fs::write(made.join("results.csv"), "1").unwrap();
    record_exec_created(&made, &before);
    std::fs::remove_file(foreign.join(".prod-code-last-used")).unwrap();

    let swept = sweep(storage, &manager, FULL).await;

    // The recent one is over the hour that is enough on a full disk.
    assert_eq!(swept.removed, [gone, recent]);
    for (path, reason) in [
        (&held, Why::InUse),
        (&nested, Why::InUse),
        (&engine, Why::InUse),
        (&base, Why::HasWorktrees),
        (&made, Why::NodeFiles),
        (&foreign, Why::Unknown),
    ] {
        assert_eq!(why(&swept, path), Some(reason), "{}", path.display());
        assert!(path.join("target/app").is_file(), "{}", path.display());
    }
    assert!(matches!(why(&swept, &worktree), Some(Why::Recent(_))));

    // Nothing holds them any more: the worktree goes first, and its base in the same sweep.
    drop(uses);
    age(&worktree, 2);
    std::fs::remove_file(made.join("results.csv")).unwrap();
    assert!(made.join(EXEC_CREATED_MARKER).exists());
    let swept = sweep(storage, &manager, FULL).await;
    assert_eq!(swept.removed.first(), Some(&worktree));
    assert!(!base.exists() && !made.exists() && !held.exists() && !nested.exists());
    assert!(engine.exists() && foreign.exists());
}

#[tokio::test]
async fn a_copy_that_got_a_user_or_a_worktree_during_the_sweep_stays() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let first = copy(storage, "first--00000001", 900, true);
    let entered = copy(storage, "entered--00000002", 800, true);
    let seeded = copy(storage, "seeded--00000003", 700, true);
    let last = copy(storage, "last--00000004", 600, true);
    let user = Mutex::new(None);
    // The free share is read again after each deletion: the first time is the moment between
    // the removal of `first` and the turn of the others.
    let free = |_: &Path| {
        let mut user = user.lock().unwrap();
        if !first.exists() && user.is_none() {
            *user = Some(WorkspaceUse::enter(&entered));
            age(&entered, 800);
            let worktree = copy(storage, "seeded--wt-00000005", 0, false);
            base_link::record(&worktree, "seeded--00000003");
        }
        Some(LOW)
    };

    let swept = prune_for_space(storage, WANTED, true, &manager, free).await;

    assert_eq!(swept.removed, [first.clone(), last]);
    assert_eq!(why(&swept, &entered), Some(Why::InUse));
    assert_eq!(why(&swept, &seeded), Some(Why::HasWorktrees));
    assert!(entered.join("target/app").is_file() && seeded.join("target/app").is_file());
}

/// A client that comes back after days compares its files first, and a new worktree is seeded from
/// the main copy. Neither copy may go before the probe has answered.
#[tokio::test]
async fn a_copy_a_probe_compares_and_the_one_it_seeds_from_stay() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let base = copy(storage, "app--00000001", 900, true);
    let worktree = copy(storage, "app--wt-00000002", 900, true);
    let lock = crate::sync::server_workspace_sync_lock(&worktree);
    let waiting = lock.lock_owned().await;
    let request = prod_code_protocol::SyncProbeRequest {
        client_workspace_root: "/tmp/app".to_string(),
        base_workspace_name: Some("app--wt-00000002".to_string()),
        seed_from: Some("app--00000001".to_string()),
        files: Vec::new(),
    };
    let probe = crate::sync::apply_sync_probe(storage, &manager, request);
    tokio::pin!(probe);
    // The probe has started and waits for another sync of the same copy.
    let started = tokio::time::timeout(Duration::from_millis(50), &mut probe).await;
    assert!(started.is_err());

    let swept = sweep(storage, &manager, FULL).await;

    assert_eq!(swept.removed, [] as [PathBuf; 0]);
    drop(waiting);
    let answer = probe.await;
    assert_eq!(Path::new(&answer.server_workspace_root), worktree);
    let swept = sweep(storage, &manager, FULL).await;
    assert!(matches!(why(&swept, &worktree), Some(Why::Recent(_))));
    assert_eq!(why(&swept, &base), Some(Why::HasWorktrees));
}

#[tokio::test]
async fn a_node_told_to_keep_main_copies_keeps_them_on_a_low_disk() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let main = copy(storage, "app--00000001", 900, false);
    let manager = WorkspaceManager::new();
    let swept = prune_for_space(storage, WANTED, false, &manager, |_| Some(FULL)).await;
    assert_eq!(why(&swept, &main), Some(Why::Setting));
    assert!(main.exists());
}

/// Clients use copies while the sweep puts them in order. The time of the last use was read at
/// every comparison, so a sort of more than 20 copies got answers that contradict each other. It
/// ended the janitor with a panic.
#[tokio::test]
async fn copies_that_are_used_while_the_sweep_sorts_them_do_not_end_it() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let copies: Vec<PathBuf> = (0..80)
        .map(|n| copy(storage, &format!("app--{n:08x}"), 30 + n, false))
        .collect();
    let manager = WorkspaceManager::new();
    let done = std::sync::atomic::AtomicBool::new(false);
    let ordering = std::sync::atomic::Ordering::Relaxed;
    std::thread::scope(|threads| {
        for client in 0..2 {
            let (copies, done) = (&copies, &done);
            threads.spawn(move || {
                for turn in (client..).step_by(7) {
                    if done.load(ordering) {
                        break;
                    }
                    age(&copies[turn as usize % copies.len()], turn % 1000);
                }
            });
        }
        // Nothing may be removed, so a sweep is done at once.
        let sweep = |_| {
            let sweep = prune_for_space(storage, WANTED, false, &manager, |_| Some(LOW));
            let sweep = std::panic::AssertUnwindSafe(sweep).catch_unwind();
            sweep.now_or_never().unwrap()
        };
        let swept: Vec<_> = (0..60).map(sweep).collect();
        done.store(true, ordering);
        let whole = |sweep: Result<SpaceSweep, _>| sweep.is_ok_and(|s| s.kept.len() == 80);
        assert!(swept.into_iter().all(whole));
    });
}

#[tokio::test]
async fn the_kept_copies_are_counted_by_reason_with_their_size() {
    let temp = tempfile::tempdir().unwrap();
    let storage = temp.path();
    let manager = WorkspaceManager::new();
    let held = copy(storage, "held--00000001", 100, true);
    copy(storage, "young--00000002", 23, true);
    copy(storage, "young--00000003", 3, true);
    copy(storage, "lib--wt-00000004", 0, false);
    let big = std::fs::File::create(held.join("target/big")).unwrap();
    big.set_len(3 << 30).unwrap();
    let _user = WorkspaceUse::enter(&held);

    let swept = sweep(storage, &manager, LOW).await;

    assert_eq!(swept.removed, [] as [PathBuf; 0]);
    let text = swept.kept_text(&CopySizes::default());
    assert_eq!(
        text,
        "main copies: 1 in use, 2 used not long ago (the first can go in 60 min); \
         worktree copies: 1 used not long ago (the first can go in 60 min)"
    );
    let mut sizes = CopySizes::default();
    sizes.refresh(
        storage,
        std::time::SystemTime::now() + Duration::from_secs(1),
    );
    let text = swept.kept_text(&sizes);
    let expected = "main copies: 1 in use (3.0 GiB), 2 used not long ago (0 MiB, the first";
    assert!(text.starts_with(expected), "{text}");
}
