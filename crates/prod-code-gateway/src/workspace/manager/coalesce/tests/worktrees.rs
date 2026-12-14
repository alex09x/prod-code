/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;

pub(super) fn checkout(root: &Path) {
    std::fs::create_dir_all(root).unwrap();
    std::fs::write(root.join("Cargo.toml"), "[package]\nname='coalesced_fixture'\nversion='0.1.0'\nedition='2021'\n[lib]\npath='lib.rs'\n").unwrap();
    std::fs::write(
        root.join("prod-code.toml"),
        "[rust]\nbuild_scripts=false\nproc_macro_srv='disabled'\n",
    )
    .unwrap();
    std::fs::write(root.join("lib.rs"), "pub fn sample() {}\n").unwrap();
}

#[tokio::test]
async fn a_failed_ridx_worktree_load_can_retry_without_touching_the_base() {
    let dir = tempfile::tempdir().unwrap();
    let base = dir.path().join("base");
    let copy = dir.path().join("base--wt-copy");
    checkout(&base);
    checkout(&copy);
    let calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let seen = calls.clone();
    let manager = Arc::new(WorkspaceManager::new().with_rust_loader(Arc::new(move |_| {
        anyhow::ensure!(seen.fetch_add(1, Ordering::SeqCst) != 0, "failed startup");
        Ok(())
    })));
    assert!(manager.get_or_load(&copy, "rust").await.is_err());
    assert!(!manager.is_loaded(&copy).await);
    let lease = manager.get_or_load(&copy, "rust").await.unwrap();
    assert_eq!(lease.root, copy);
    assert!(!manager.is_loaded(&base).await);
    assert_eq!(calls.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn replacing_an_engine_publishes_one_new_workspace_and_releases_the_old_one() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("replace-workspace");
    let manager = Arc::new(WorkspaceManager::new());
    let old = Arc::new(SharedWorkspace::new(
        root.clone(),
        "old".into(),
        None,
        None,
        None,
        None,
    ));
    manager.insert_ready_for_test(Arc::clone(&old)).await;
    let lease = manager
        .get_or_load_direct(&root, "unavailable-fixture")
        .await
        .unwrap();
    assert_eq!(lease.engine, "unavailable-fixture");
    assert_eq!(lease.root, root);
    assert!(old.unloaded.load(Ordering::SeqCst));
    assert!(!Arc::ptr_eq(&old, lease.workspace()));
    assert!(Arc::ptr_eq(
        lease.workspace(),
        manager
            .get_or_load_direct(&root, "unavailable-fixture")
            .await
            .unwrap()
            .workspace()
    ));
    assert_eq!(manager.loaded_count().await, 1);
}

#[tokio::test]
async fn worktree_without_a_base_loads_its_own_ridx() {
    let temp = tempfile::tempdir().unwrap();
    let copy = temp.path().join("demo--wt-aabbccdd");
    checkout(&copy);
    let manager = Arc::new(WorkspaceManager::new());
    let lease = manager.get_or_load(&copy, "rust").await.unwrap();
    assert!(lease.generic_engine.as_ref().unwrap().config.is_ridx());
    assert!(lease.base_workspace.is_none());
    assert_eq!(lease.root, copy);
}
