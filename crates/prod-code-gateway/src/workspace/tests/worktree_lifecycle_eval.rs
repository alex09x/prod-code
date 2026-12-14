/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::sync::Arc;
use std::time::Duration;

use super::fixtures::host;
use crate::workspace::manager::WorkspaceManager;
use crate::workspace::paths::worktree_suffix;

async fn wait_for_retirement(engine: std::sync::Weak<prod_code_engine_generic::GenericLspEngine>) {
    tokio::time::timeout(Duration::from_secs(5), async {
        while engine.upgrade().is_some() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("the last lease retires its server");
}

#[tokio::test]
async fn an_unloaded_worktree_keeps_its_ridx_until_the_last_lease_drops() {
    let temp_dir = tempfile::tempdir().unwrap();
    let storage = temp_dir.path();
    let base_dir = storage.join("sample-repo");
    std::fs::create_dir_all(base_dir.join("src")).unwrap();
    std::fs::write(
        base_dir.join("Cargo.toml"),
        "[package]\nname = \"sample-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        base_dir.join("src/lib.rs"),
        "pub fn base_func() -> u32 { 42 }\n",
    )
    .unwrap();

    let wt_dir = storage.join(format!("sample-repo{}", worktree_suffix("client-wt-path")));
    std::fs::create_dir_all(wt_dir.join("src")).unwrap();
    std::fs::write(
        wt_dir.join("Cargo.toml"),
        "[package]\nname = \"sample-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        wt_dir.join("src/lib.rs"),
        "pub fn base_func() -> u32 { 100 }\n",
    )
    .unwrap();

    let manager = Arc::new(WorkspaceManager::new());
    let _base_lease = manager.get_or_load(&base_dir, "rust").await.unwrap();
    let wt_lease = manager.get_or_load(&wt_dir, "rust").await.unwrap();
    let engine = Arc::downgrade(wt_lease.generic_engine.as_ref().unwrap());
    manager.unload_under(&wt_dir).await;
    assert!(!manager.is_loaded(&wt_dir).await);
    assert!(engine.upgrade().unwrap().is_alive());
    drop(wt_lease);
    wait_for_retirement(engine).await;
    assert!(manager.is_loaded(&base_dir).await);
}

#[tokio::test]
async fn repeated_validation_views_reuse_one_private_ridx_per_worktree() {
    let temp_dir = tempfile::tempdir().unwrap();
    let storage = temp_dir.path();
    let base_dir = storage.join("sample-repo");
    std::fs::create_dir_all(base_dir.join("src")).unwrap();
    std::fs::write(
        base_dir.join("Cargo.toml"),
        "[package]\nname = \"sample-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        base_dir.join("src/lib.rs"),
        "pub fn base_func() -> u32 { 42 }\n",
    )
    .unwrap();

    let wt_dir = storage.join(format!("sample-repo{}", worktree_suffix("client-wt-path")));
    std::fs::create_dir_all(wt_dir.join("src")).unwrap();
    std::fs::write(
        wt_dir.join("Cargo.toml"),
        "[package]\nname = \"sample-repo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(
        wt_dir.join("src/lib.rs"),
        "pub fn base_func() -> u32 { 100 }\n",
    )
    .unwrap();

    let manager = Arc::new(WorkspaceManager::new());
    let _base_lease = manager.get_or_load(&base_dir, "rust").await.unwrap();
    let wt_lease = manager.get_or_load(&wt_dir, "rust").await.unwrap();
    let wt_ws = wt_lease.workspace();

    let admission = Arc::new(crate::admission::Admission::unbounded());

    // Repeatedly request validation views on the worktree
    let mut val_views = Vec::new();
    for _ in 0..5 {
        let val_ws = wt_ws.validation_view(&admission).await.unwrap();
        val_views.push(val_ws);
    }

    let validator = val_views[0].generic_engine.as_ref().unwrap();
    assert!(!Arc::ptr_eq(
        validator,
        wt_ws.generic_engine.as_ref().unwrap()
    ));
    assert!(
        val_views
            .iter()
            .all(|v| Arc::ptr_eq(v.generic_engine.as_ref().unwrap(), validator))
    );
    let weak = Arc::downgrade(validator);
    drop(val_views);
    manager.unload_under(&wt_dir).await;
    drop(wt_lease);
    wait_for_retirement(weak).await;
}

#[tokio::test]
async fn validation_capacity_refusal_does_not_share_the_primary_ridx() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='isolated'\nversion='1.0.0'\n[lib]\npath='lib.rs'\n",
    )
    .unwrap();
    std::fs::write(root.join("lib.rs"), "pub fn entry() {}").unwrap();
    let manager = Arc::new(WorkspaceManager::new());
    let lease = manager.get_or_load(root, "rust").await.unwrap();
    let admission = Arc::new(crate::admission::Admission::with_probe(
        crate::admission::scripted_probe(vec![host(99, 100)]),
        2048,
        Duration::ZERO,
    ));
    assert!(lease.workspace().validation_view(&admission).await.is_err());
    assert!(lease.generic_engine.as_ref().unwrap().is_alive());
    assert!(lease.generic_validation.lock().await.is_none());
}
